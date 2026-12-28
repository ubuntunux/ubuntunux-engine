//! Safe executable `RenderGraph` runner (`Phase 7-A`, `ADR-008` / `ADR-009`).
//!
//! Bridges declarative `RenderFeature` nodes with the `rhi_vk` command recording backend
//! using dual-resolution coordinates (`InternalRenderExtent` <-> `DisplayOutputExtent`).

use crate::passes::aov_inspector::AovInspectorFeature;
use crate::render_graph::{
    CompiledPassBarrier, CompiledRenderGraph, DualResolutionConfig, PassBuilder, RenderFeature,
    RenderGraph, RgExtentSpace, RgFormat, RgResourceKind, RgUsage, RgViewDim,
};
use crate::rhi::RenderError;
use core_schema::RenderFramePacket;
use serde::{Deserialize, Serialize};

/// Per-frame execution telemetry produced by `execute_compiled_graph`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RgFrameExecutionStats {
    pub passes_executed: usize,
    pub barriers_submitted: usize,
    pub internal_extent: [u32; 2],
    pub display_extent: [u32; 2],
    pub render_scale: f32,
    pub mip_lod_bias: f32,
    pub transient_unaliased_bytes: u64,
    pub transient_aliased_bytes: u64,
    pub transient_saved_bytes: u64,
    pub aov_active: bool,
}

/// Safe command recording sink implemented by `rhi_vk::rg_backend`.
pub trait RgGpuCommandSink {
    fn emit_pass_barriers(&mut self, barriers: &[CompiledPassBarrier]) -> Result<(), RenderError>;
    fn begin_profiler_pass(&mut self, pass_id: &'static str);
    fn end_profiler_pass(&mut self);
    fn record_scene_pbr_internal(&mut self, packet: &RenderFramePacket) -> Result<(), RenderError>;
    fn record_lookdev_postfx(&mut self, packet: &RenderFramePacket) -> Result<(), RenderError>;
    fn record_resolve_to_display(&mut self) -> Result<(), RenderError>;
    fn record_aov_inspector(&mut self, packet: &RenderFramePacket) -> Result<(), RenderError>;
    fn record_present_or_readback(&mut self, is_offscreen: bool) -> Result<(), RenderError>;
}

/// Borrowed execution context passed to each enabled `RenderFeature::record_gpu`.
pub struct RgPassExecContext<'a> {
    pub pass_index: usize,
    pub dual_res: DualResolutionConfig,
    pub packet: &'a RenderFramePacket,
    pub sink: &'a mut dyn RgGpuCommandSink,
}

/// Pass 0: Renders 3D opaque/transparent PBR geometry at `InternalRenderExtent` with Reversed-Z.
#[derive(Clone, Debug)]
pub struct ScenePbrInternalFeature {
    pub enabled: bool,
}

impl RenderFeature for ScenePbrInternalFeature {
    fn id(&self) -> &'static str {
        "scene_depth_and_pbr_pass"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let color = graph.declare_image(
            "internal_color",
            RgResourceKind::ColorAttachment,
            RgExtentSpace::Internal,
            RgViewDim::D2,
            RgFormat::Rgba8Srgb,
            1,
            true,
        );
        // Transient depth ends at pass 0 so post-FX/AOV scratch images can safely alias its VRAM.
        let depth = graph.declare_image(
            "internal_depth",
            RgResourceKind::DepthAttachment,
            RgExtentSpace::Internal,
            RgViewDim::D2,
            RgFormat::D32Sfloat,
            1,
            true,
        );
        builder.write(color, RgUsage::WriteColor);
        builder.write(depth, RgUsage::WriteDepth);
    }
    fn record_gpu(&self, ctx: &mut RgPassExecContext<'_>) -> Result<(), RenderError> {
        ctx.sink.record_scene_pbr_internal(ctx.packet)
    }
}

/// Pass 1: Compute Look-Dev Post-FX operating at `InternalRenderExtent`.
#[derive(Clone, Debug)]
pub struct LookDevComputeFeature {
    pub enabled: bool,
}

impl RenderFeature for LookDevComputeFeature {
    fn id(&self) -> &'static str {
        "lookdev_postfx_compute"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let color = graph.declare_image(
            "internal_color",
            RgResourceKind::ColorAttachment,
            RgExtentSpace::Internal,
            RgViewDim::D2,
            RgFormat::Rgba8Srgb,
            1,
            true,
        );
        let src = graph.declare_image(
            "internal_postfx_src",
            RgResourceKind::StorageImage,
            RgExtentSpace::Internal,
            RgViewDim::D2,
            RgFormat::Rgba8Unorm,
            1,
            true,
        );
        let dst = graph.declare_image(
            "internal_postfx_dst",
            RgResourceKind::StorageImage,
            RgExtentSpace::Internal,
            RgViewDim::D2,
            RgFormat::Rgba8Unorm,
            1,
            true,
        );
        builder.read(color, RgUsage::TransferSrc);
        builder.write(src, RgUsage::TransferDst);
        builder.write(dst, RgUsage::WriteStorage);
    }
    fn record_gpu(&self, ctx: &mut RgPassExecContext<'_>) -> Result<(), RenderError> {
        ctx.sink.record_lookdev_postfx(ctx.packet)
    }
}

/// Pass 2: Resolves/upscales `InternalRenderExtent` to native `1.0x` `DisplayOutputExtent`.
#[derive(Clone, Debug)]
pub struct ResolveToDisplayFeature {
    pub enabled: bool,
    pub lookdev_active: bool,
}

impl RenderFeature for ResolveToDisplayFeature {
    fn id(&self) -> &'static str {
        "resolve_to_display"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let src = if self.lookdev_active {
            graph.declare_image(
                "internal_postfx_dst",
                RgResourceKind::StorageImage,
                RgExtentSpace::Internal,
                RgViewDim::D2,
                RgFormat::Rgba8Unorm,
                1,
                true,
            )
        } else {
            graph.declare_image(
                "internal_color",
                RgResourceKind::ColorAttachment,
                RgExtentSpace::Internal,
                RgViewDim::D2,
                RgFormat::Rgba8Srgb,
                1,
                true,
            )
        };
        let display = graph.declare_image(
            "display_output",
            RgResourceKind::ColorAttachment,
            RgExtentSpace::Display,
            RgViewDim::D2,
            RgFormat::Rgba8Srgb,
            1,
            false,
        );
        builder.read(src, RgUsage::BlitSrc);
        builder.write(display, RgUsage::BlitDst);
    }
    fn record_gpu(&self, ctx: &mut RgPassExecContext<'_>) -> Result<(), RenderError> {
        ctx.sink.record_resolve_to_display()
    }
}

/// Pass 4: Final output transition (`readback_transfer` for headless offscreen, `present_transfer` for swapchain).
#[derive(Clone, Debug)]
pub struct PresentOrReadbackFeature {
    pub enabled: bool,
    pub is_offscreen: bool,
}

impl RenderFeature for PresentOrReadbackFeature {
    fn id(&self) -> &'static str {
        if self.is_offscreen {
            "readback_transfer"
        } else {
            "present_transfer"
        }
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let display = graph.declare_image(
            "display_output",
            RgResourceKind::ColorAttachment,
            RgExtentSpace::Display,
            RgViewDim::D2,
            RgFormat::Rgba8Srgb,
            1,
            false,
        );
        if self.is_offscreen {
            builder.read(display, RgUsage::TransferSrc);
        } else {
            builder.read(display, RgUsage::Present);
        }
    }
    fn record_gpu(&self, ctx: &mut RgPassExecContext<'_>) -> Result<(), RenderError> {
        ctx.sink.record_present_or_readback(self.is_offscreen)
    }
}

/// Builds the unified runtime `RenderGraph` shared by both offscreen and swapchain frames.
pub fn build_runtime_frame_graph(
    dual_res: DualResolutionConfig,
    enable_lookdev: bool,
    enable_aov: bool,
    is_offscreen: bool,
) -> RenderGraph {
    let mut g = RenderGraph::new();
    g.set_dual_resolution(dual_res);
    g.add_feature(ScenePbrInternalFeature { enabled: true });
    g.add_feature(LookDevComputeFeature {
        enabled: enable_lookdev,
    });
    g.add_feature(ResolveToDisplayFeature {
        enabled: true,
        lookdev_active: enable_lookdev,
    });
    g.add_feature(AovInspectorFeature {
        enabled: enable_aov,
    });
    g.add_feature(PresentOrReadbackFeature {
        enabled: true,
        is_offscreen,
    });
    g
}

/// Executes every compiled pass in deterministic order, emitting barriers and profiler scopes.
pub fn execute_compiled_graph(
    graph: &RenderGraph,
    compiled: &CompiledRenderGraph,
    packet: &RenderFramePacket,
    sink: &mut dyn RgGpuCommandSink,
) -> Result<RgFrameExecutionStats, RenderError> {
    let mut passes_executed = 0usize;
    let mut barriers_submitted = 0usize;
    let mut aov_active = false;

    for plan in &compiled.pass_plans {
        let Some(feature) = graph
            .features()
            .iter()
            .find(|f| f.enabled() && f.id() == plan.feature_id)
        else {
            continue;
        };
        sink.emit_pass_barriers(&plan.pre_barriers)?;
        barriers_submitted += plan.pre_barriers.len();
        sink.begin_profiler_pass(feature.id());
        let mut ctx = RgPassExecContext {
            pass_index: plan.pass_index,
            dual_res: compiled.dual_res,
            packet,
            sink,
        };
        let res = feature.record_gpu(&mut ctx);
        sink.end_profiler_pass();
        res?;
        if feature.id() == "live_aov_inspector" {
            aov_active = true;
        }
        passes_executed += 1;
    }

    let (iw, ih) = compiled.dual_res.internal_extent();
    let (dw, dh) = compiled.dual_res.display_extent();
    Ok(RgFrameExecutionStats {
        passes_executed,
        barriers_submitted,
        internal_extent: [iw, ih],
        display_extent: [dw, dh],
        render_scale: compiled.dual_res.render_scale,
        mip_lod_bias: compiled.dual_res.mip_lod_bias(),
        transient_unaliased_bytes: compiled.aliasing_plan.unaliased_bytes,
        transient_aliased_bytes: compiled.aliasing_plan.aliased_bytes,
        transient_saved_bytes: compiled.aliasing_plan.saved_bytes,
        aov_active,
    })
}
