//! Live `RenderGraph` AOV Inspector pass (`Phase 7-A`, `ADR-008`).
//!
//! Mirrors and upgrades `RustEngine3D`'s `render_debug_target_overlay` to support
//! real-time inspection of `2D`, `2DArray`, `3D` (Froxel), and `Cube` (IBL) targets
//! at native display resolution (`1.0x`), fullscreen or Picture-in-Picture.

use crate::render_graph::{
    PassBuilder, RenderFeature, RenderGraph, RgExtentSpace, RgFormat, RgResourceKind, RgUsage,
    RgViewDim,
};
use crate::rg_executor::RgPassExecContext;
use crate::rhi::RenderError;
use serde::{Deserialize, Serialize};

/// Matches `VkImageViewType` numeric tags consumed by `aov_inspector.comp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum AovViewType {
    Texture2D = 1,
    Texture3D = 2,
    TextureCube = 3,
    Texture2DArray = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum AovChannelMode {
    Rgba = 0,
    Alpha = 1,
    Red = 2,
    Green = 3,
    Blue = 4,
    DepthLinear = 5,
    AbsRgb = 6,
}

/// Runtime configuration controlling which AOV target is inspected and how it is displayed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AovInspectConfig {
    pub enabled: bool,
    pub target_name: String,
    pub mip_level: u32,
    /// `None` tiles all array layers / 3D slices into a grid; `Some(i)` shows layer/slice `i`.
    pub slice_or_layer: Option<u32>,
    pub channel_mode: AovChannelMode,
    pub range_min: f32,
    pub range_max: f32,
    /// Normalized `[x, y, w, h]` output rect in `[0, 1]`. `None` renders fullscreen.
    pub pip_rect: Option<[f32; 4]>,
}

impl Default for AovInspectConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            target_name: "internal_color".to_owned(),
            mip_level: 0,
            slice_or_layer: None,
            channel_mode: AovChannelMode::Rgba,
            range_min: 0.0,
            range_max: 1.0,
            pip_rect: None,
        }
    }
}

/// Metadata describing an inspectable RenderGraph target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AovTargetInfo {
    pub name: String,
    pub view_type: AovViewType,
    pub width: u32,
    pub height: u32,
    pub depth_or_layers: u32,
    pub mip_levels: u32,
}

/// 48-byte push constant block matching `shaders/glsl/postfx/aov_inspector.comp`.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct AovPushConstants {
    pub dst_width: u32,
    pub dst_height: u32,
    pub view_type: u32,
    pub mip_level: u32,
    pub slice_or_layer: i32,
    pub channel_mode: u32,
    pub range_min: f32,
    pub range_max: f32,
    pub rect_x: u32,
    pub rect_y: u32,
    pub rect_w: u32,
    pub rect_h: u32,
}

const _: () = assert!(std::mem::size_of::<AovPushConstants>() == 48);

impl AovPushConstants {
    pub fn from_config(
        cfg: &AovInspectConfig,
        view_type: AovViewType,
        dst_width: u32,
        dst_height: u32,
    ) -> Self {
        let (rx, ry, rw, rh) = if let Some([nx, ny, nw, nh]) = cfg.pip_rect {
            let x = (nx.clamp(0.0, 1.0) * dst_width as f32).round() as u32;
            let y = (ny.clamp(0.0, 1.0) * dst_height as f32).round() as u32;
            let w = (nw.clamp(0.01, 1.0) * dst_width as f32).round().max(1.0) as u32;
            let h = (nh.clamp(0.01, 1.0) * dst_height as f32).round().max(1.0) as u32;
            (
                x.min(dst_width.saturating_sub(1)),
                y.min(dst_height.saturating_sub(1)),
                w.min(dst_width.saturating_sub(x)).max(1),
                h.min(dst_height.saturating_sub(y)).max(1),
            )
        } else {
            (0, 0, dst_width.max(1), dst_height.max(1))
        };
        Self {
            dst_width: dst_width.max(1),
            dst_height: dst_height.max(1),
            view_type: view_type as u32,
            mip_level: cfg.mip_level,
            slice_or_layer: cfg.slice_or_layer.map(|v| v as i32).unwrap_or(-1),
            channel_mode: cfg.channel_mode as u32,
            range_min: cfg.range_min,
            range_max: cfg.range_max.max(cfg.range_min + 1e-4),
            rect_x: rx,
            rect_y: ry,
            rect_w: rw,
            rect_h: rh,
        }
    }
}

/// Executable `RenderFeature` that overlays or displays an inspected AOV target at 1.0x resolution.
#[derive(Clone, Debug)]
pub struct AovInspectorFeature {
    pub enabled: bool,
}

impl RenderFeature for AovInspectorFeature {
    fn id(&self) -> &'static str {
        "live_aov_inspector"
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let internal_color = graph.declare_image(
            "internal_color",
            RgResourceKind::ColorAttachment,
            RgExtentSpace::Internal,
            RgViewDim::D2,
            RgFormat::Rgba8Srgb,
            1,
            true,
        );
        let aov_out = graph.declare_image(
            "aov_display_buffer",
            RgResourceKind::StorageImage,
            RgExtentSpace::Display,
            RgViewDim::D2,
            RgFormat::Rgba8Unorm,
            1,
            true,
        );
        let display = graph.declare_image(
            "display_output",
            RgResourceKind::ColorAttachment,
            RgExtentSpace::Display,
            RgViewDim::D2,
            RgFormat::Rgba8Srgb,
            1,
            false,
        );
        builder.read(internal_color, RgUsage::ReadSampled);
        builder.write(aov_out, RgUsage::WriteStorage);
        builder.write(display, RgUsage::BlitDst);
    }

    fn record_gpu(&self, ctx: &mut RgPassExecContext<'_>) -> Result<(), RenderError> {
        ctx.sink.record_aov_inspector(ctx.packet)
    }
}
