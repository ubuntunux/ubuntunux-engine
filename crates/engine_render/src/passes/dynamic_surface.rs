//! Safe, on-demand dirty-stamp `RenderFeature` (`Phase 7-B`, `ADR-008` / `ADR-009`).
//!
//! Generalizes `StoneAge`'s `CaveMural` offscreen stamp RT to any persistent
//! surface texture (scorch marks, impact decals, painted murals, territory overlays).
//! Clean frames incur zero stamp work.

use crate::render_graph::{
    PassBuilder, RenderFeature, RenderGraph, RgExtentSpace, RgFormat, RgResourceKind, RgUsage,
    RgViewDim,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DynamicSurfaceStampRequest {
    pub target_id: String,
    pub uv_center: [f32; 2],
    pub uv_radius: f32,
    pub color_rgba: [f32; 4],
    pub rotation_rad: f32,
}

#[derive(Clone, Debug)]
pub struct DynamicSurfaceStampFeature {
    pub enabled: bool,
    pub target_size: u32,
    pending: Vec<DynamicSurfaceStampRequest>,
}

impl DynamicSurfaceStampFeature {
    pub fn new(target_size: u32) -> Self {
        Self {
            enabled: false,
            target_size: target_size.max(64),
            pending: Vec::new(),
        }
    }

    pub fn mark_dirty(&mut self, request: DynamicSurfaceStampRequest) {
        self.pending.push(request);
        self.enabled = true;
    }

    pub fn is_dirty(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn pending_stamps(&self) -> &[DynamicSurfaceStampRequest] {
        &self.pending
    }

    pub fn clear_dirty(&mut self) -> usize {
        let count = self.pending.len();
        self.pending.clear();
        self.enabled = false;
        count
    }
}

impl RenderFeature for DynamicSurfaceStampFeature {
    fn id(&self) -> &'static str {
        "dynamic_surface_stamp"
    }

    fn enabled(&self) -> bool {
        self.enabled && !self.pending.is_empty()
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let rt = graph.declare_image(
            "dynamic_surface_rt",
            RgResourceKind::ColorAttachment,
            RgExtentSpace::Fixed {
                width: self.target_size,
                height: self.target_size,
                depth_or_layers: 1,
            },
            RgViewDim::D2,
            RgFormat::Rgba8Unorm,
            1,
            false,
        );
        builder.write(rt, RgUsage::WriteColor);
    }
}
