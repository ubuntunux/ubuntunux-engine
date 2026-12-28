//! Vulkan 1.3 executable backend for `RenderGraph` (`Phase 7-A`, `ADR-008` / `ADR-009`).
//!
//! Manages compiled graph caching, real `AliasedTransientPool` allocation via `L1VramPool`,
//! `vkCmdPipelineBarrier2` emission, dual-resolution blit/resolve, and unified
//! offscreen / swapchain pass recording.

use crate::passes::{AovInspectConfig, evaluate_atmosphere_probe};
use crate::render_graph::{
    CompiledPassBarrier, CompiledRenderGraph, DualResolutionConfig, RenderGraph, RgResourceId,
    RgViewDim,
};
use crate::rg_executor::RgGpuCommandSink;
use crate::rhi::RenderError;
use crate::rhi_vk::allocator::{AliasedTransientPool, L1VramPool};
use crate::rhi_vk::aov_pass::AovInspectorPipeline;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::postfx::{LookDevPostFxPipeline, LookDevPushConstants};
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::rg_helpers::{build_transient_image_specs, usage_to_vk};
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use core_schema::RenderFramePacket;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
struct GraphCacheKey {
    display_w: u32,
    display_h: u32,
    internal_w: u32,
    internal_h: u32,
    enable_lookdev: bool,
    enable_aov: bool,
    is_offscreen: bool,
}

/// Persistent Vulkan state backing the compiled runtime `RenderGraph`.
#[derive(Default)]
pub(crate) struct VkRenderGraphRuntime {
    cache_key: Option<GraphCacheKey>,
    pub(crate) graph: RenderGraph,
    pub(crate) compiled: Option<CompiledRenderGraph>,
    pub(crate) transient_pool: AliasedTransientPool,
}

impl VkRenderGraphRuntime {
    pub(crate) fn ensure_compiled(
        &mut self,
        ctx: &VkContext,
        vram_pool: &mut L1VramPool,
        dual_res: DualResolutionConfig,
        enable_lookdev: bool,
        enable_aov: bool,
        is_offscreen: bool,
    ) -> Result<(), RenderError> {
        let (dw, dh) = dual_res.display_extent();
        let (iw, ih) = dual_res.internal_extent();
        let key = GraphCacheKey {
            display_w: dw,
            display_h: dh,
            internal_w: iw,
            internal_h: ih,
            enable_lookdev,
            enable_aov,
            is_offscreen,
        };
        if self.cache_key == Some(key) && self.compiled.is_some() {
            return Ok(());
        }

        ctx.wait_idle();
        vram_pool.free_aliased_pool(&ctx.device, &mut self.transient_pool);

        let mut graph = crate::rg_executor::build_runtime_frame_graph(
            dual_res,
            enable_lookdev,
            enable_aov,
            is_offscreen,
        );
        let compiled = graph.compile();

        let specs = build_transient_image_specs(&compiled);
        self.transient_pool = vram_pool.allocate_aliased_images(&ctx.device, &specs)?;
        self.graph = graph;
        self.compiled = Some(compiled);
        self.cache_key = Some(key);
        Ok(())
    }

    pub(crate) fn destroy(&mut self, device: &ash::Device, vram_pool: &mut L1VramPool) {
        vram_pool.free_aliased_pool(device, &mut self.transient_pool);
        self.compiled = None;
        self.cache_key = None;
    }
}

pub(crate) struct VkRgSink<'a, F>
where
    F: FnMut(vk::CommandBuffer, vk::ImageView, vk::ImageView, u32, u32, &RenderFramePacket),
{
    pub(crate) device: &'a ash::Device,
    pub(crate) cmd: vk::CommandBuffer,
    pub(crate) profiler: &'a mut VkGpuProfiler,
    pub(crate) current_pass_handle: Option<usize>,
    pub(crate) compiled: &'a CompiledRenderGraph,
    pub(crate) transient_pool: &'a AliasedTransientPool,
    pub(crate) display_image: vk::Image,
    pub(crate) display_extent: (u32, u32),
    pub(crate) internal_extent: (u32, u32),
    pub(crate) readback_buffer: Option<vk::Buffer>,
    pub(crate) postfx: Option<&'a LookDevPostFxPipeline>,
    pub(crate) aov_pass: Option<&'a AovInspectorPipeline>,
    pub(crate) aov_cfg: &'a AovInspectConfig,
    pub(crate) layouts: BTreeMap<RgResourceId, vk::ImageLayout>,
    pub(crate) record_scene: F,
}

impl<'a, F> VkRgSink<'a, F>
where
    F: FnMut(vk::CommandBuffer, vk::ImageView, vk::ImageView, u32, u32, &RenderFramePacket),
{
    fn resolve_image(
        &self,
        name: &str,
    ) -> Option<(vk::Image, vk::ImageView, vk::ImageAspectFlags)> {
        if name == "display_output" {
            return Some((
                self.display_image,
                vk::ImageView::null(),
                vk::ImageAspectFlags::COLOR,
            ));
        }
        self.transient_pool
            .find_image(name)
            .map(|img| (img.image, img.view, img.aspect))
    }
}

impl<'a, F> RgGpuCommandSink for VkRgSink<'a, F>
where
    F: FnMut(vk::CommandBuffer, vk::ImageView, vk::ImageView, u32, u32, &RenderFramePacket),
{
    #[allow(unsafe_code)]
    fn emit_pass_barriers(&mut self, barriers: &[CompiledPassBarrier]) -> Result<(), RenderError> {
        for b in barriers {
            let Some(res) = self.compiled.resources.get(b.resource.0 as usize) else {
                continue;
            };
            if res.kind.is_buffer() {
                continue;
            }
            // Skip virtual `aov_display_buffer` barrier when AovInspector owns its persistent output storage.
            if res.name == "aov_display_buffer" {
                continue;
            }
            let Some((image, _, aspect)) = self.resolve_image(&res.name) else {
                continue;
            };
            let (dst_stage, dst_access, new_layout) = usage_to_vk(b.new_usage);
            let (src_stage, src_access, old_layout) = if b.is_alias_init {
                (
                    vk::PipelineStageFlags2::ALL_COMMANDS,
                    vk::AccessFlags2::MEMORY_WRITE,
                    vk::ImageLayout::UNDEFINED,
                )
            } else if let Some(prev_u) = b.old_usage {
                let (s, a, _) = usage_to_vk(prev_u);
                let l = self
                    .layouts
                    .get(&b.resource)
                    .copied()
                    .unwrap_or(vk::ImageLayout::UNDEFINED);
                (s, a, l)
            } else {
                (
                    vk::PipelineStageFlags2::TOP_OF_PIPE,
                    vk::AccessFlags2::NONE,
                    vk::ImageLayout::UNDEFINED,
                )
            };
            cmd_image_barrier2_ex(
                self.device,
                self.cmd,
                image,
                aspect,
                0,
                res.mip_levels,
                0,
                if res.view_dim == RgViewDim::Cube {
                    6
                } else {
                    res.depth_or_layers
                },
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                old_layout,
                new_layout,
                src_stage,
                src_access,
                dst_stage,
                dst_access,
            );
            self.layouts.insert(b.resource, new_layout);
        }
        Ok(())
    }

    fn begin_profiler_pass(&mut self, pass_id: &'static str) {
        self.current_pass_handle = self.profiler.begin_pass(self.device, self.cmd, pass_id);
    }

    fn end_profiler_pass(&mut self) {
        let h = self.current_pass_handle.take();
        self.profiler.end_pass(self.device, self.cmd, h);
    }

    fn record_scene_pbr_internal(&mut self, packet: &RenderFramePacket) -> Result<(), RenderError> {
        let color = self
            .transient_pool
            .find_image("internal_color")
            .ok_or_else(|| RenderError::Vulkan("missing transient internal_color".to_owned()))?;
        let depth = self
            .transient_pool
            .find_image("internal_depth")
            .ok_or_else(|| RenderError::Vulkan("missing transient internal_depth".to_owned()))?;
        (self.record_scene)(
            self.cmd,
            color.view,
            depth.view,
            self.internal_extent.0,
            self.internal_extent.1,
            packet,
        );
        Ok(())
    }

    #[allow(unsafe_code)]
    fn record_lookdev_postfx(&mut self, packet: &RenderFramePacket) -> Result<(), RenderError> {
        let Some(pf) = self.postfx else {
            return Ok(());
        };
        let color = self
            .transient_pool
            .find_image("internal_color")
            .ok_or_else(|| RenderError::Vulkan("missing internal_color".to_owned()))?;
        let src = self
            .transient_pool
            .find_image("internal_postfx_src")
            .ok_or_else(|| RenderError::Vulkan("missing internal_postfx_src".to_owned()))?;
        let dst = self
            .transient_pool
            .find_image("internal_postfx_dst")
            .ok_or_else(|| RenderError::Vulkan("missing internal_postfx_dst".to_owned()))?;
        let (width, height) = self.internal_extent;

        // Rebind compute descriptor set to current aliased transient storage images.
        pf.update_storage_views(self.device, src.view, dst.view);

        let copy_region = [vk::ImageCopy {
            src_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            src_offset: vk::Offset3D::default(),
            dst_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            dst_offset: vk::Offset3D::default(),
            extent: vk::Extent3D {
                width,
                height,
                depth: 1,
            },
        }];
        unsafe {
            self.device.cmd_copy_image(
                self.cmd,
                color.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                src.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &copy_region,
            );
        }

        // Transition src TRANSFER_DST -> GENERAL inside pass before compute read.
        cmd_image_barrier2_ex(
            self.device,
            self.cmd,
            src.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::GENERAL,
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
        );

        let probe = evaluate_atmosphere_probe(
            packet.environment.time_of_day_hours,
            packet.environment.sun_direction.y,
        );
        let auto_gain = if packet.lookdev.auto_exposure_enabled {
            let ev = (-probe.ambient_ev * 0.35).clamp(packet.lookdev.min_ev, packet.lookdev.max_ev);
            2.0_f32.powf(ev * 0.45)
        } else {
            1.0
        };
        let mut flags = 0u32;
        if packet.lookdev.pixel_art_16bit {
            flags |= 1;
        }
        if packet.lookdev.dof_aperture > 0.001 {
            flags |= 2;
        }
        if packet.lookdev.fog_scattering > 0.001 {
            flags |= 4;
        }
        let pc = LookDevPushConstants {
            width,
            height,
            exposure: packet.lookdev.exposure,
            auto_exposure_gain: auto_gain,
            flags,
            pixel_scale: packet.lookdev.pixel_scale.max(1),
            edge_outline_strength: packet.lookdev.edge_outline_strength,
            fog_strength: packet.lookdev.fog_scattering,
            dof_strength: packet.lookdev.dof_aperture,
            sky_tint_r: probe.horizon_rgb[0],
            sky_tint_g: probe.horizon_rgb[1],
            sky_tint_b: probe.horizon_rgb[2],
        };
        unsafe {
            self.device
                .cmd_bind_pipeline(self.cmd, vk::PipelineBindPoint::COMPUTE, pf.pipeline);
            self.device.cmd_bind_descriptor_sets(
                self.cmd,
                vk::PipelineBindPoint::COMPUTE,
                pf.pipeline_layout,
                0,
                &[pf.descriptor_set],
                &[],
            );
            let pc_bytes = std::slice::from_raw_parts(
                (&pc as *const LookDevPushConstants) as *const u8,
                std::mem::size_of::<LookDevPushConstants>(),
            );
            self.device.cmd_push_constants(
                self.cmd,
                pf.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                pc_bytes,
            );
            self.device
                .cmd_dispatch(self.cmd, width.div_ceil(8), height.div_ceil(8), 1);
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    fn record_resolve_to_display(&mut self) -> Result<(), RenderError> {
        let src_name = if self.postfx.is_some() {
            "internal_postfx_dst"
        } else {
            "internal_color"
        };
        let src = self
            .transient_pool
            .find_image(src_name)
            .ok_or_else(|| RenderError::Vulkan(format!("missing resolve source {src_name}")))?;
        let region = [vk::ImageBlit {
            src_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            src_offsets: [
                vk::Offset3D::default(),
                vk::Offset3D {
                    x: self.internal_extent.0 as i32,
                    y: self.internal_extent.1 as i32,
                    z: 1,
                },
            ],
            dst_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            dst_offsets: [
                vk::Offset3D::default(),
                vk::Offset3D {
                    x: self.display_extent.0 as i32,
                    y: self.display_extent.1 as i32,
                    z: 1,
                },
            ],
        }];
        unsafe {
            self.device.cmd_blit_image(
                self.cmd,
                src.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                self.display_image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &region,
                vk::Filter::LINEAR,
            );
        }
        Ok(())
    }

    fn record_aov_inspector(&mut self, _packet: &RenderFramePacket) -> Result<(), RenderError> {
        let Some(aov) = self.aov_pass else {
            return Ok(());
        };
        let internal = self
            .transient_pool
            .find_image("internal_color")
            .ok_or_else(|| RenderError::Vulkan("missing internal_color for AOV".to_owned()))?;
        // `internal_color` is already transitioned to SHADER_READ_ONLY_OPTIMAL by `emit_pass_barriers`.
        aov.record_dispatch(
            self.device,
            self.cmd,
            self.aov_cfg,
            internal.view,
            self.display_image,
            self.display_extent.0,
            self.display_extent.1,
        );
        Ok(())
    }

    #[allow(unsafe_code)]
    fn record_present_or_readback(&mut self, is_offscreen: bool) -> Result<(), RenderError> {
        if !is_offscreen {
            return Ok(());
        }
        let Some(rb) = self.readback_buffer else {
            return Ok(());
        };
        let copy = [vk::BufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_offset: vk::Offset3D::default(),
            image_extent: vk::Extent3D {
                width: self.display_extent.0,
                height: self.display_extent.1,
                depth: 1,
            },
        }];
        unsafe {
            self.device.cmd_copy_image_to_buffer(
                self.cmd,
                self.display_image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                rb,
                &copy,
            );
        }
        Ok(())
    }
}
