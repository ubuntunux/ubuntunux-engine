//! In-place Deferred Decal Projection `RenderFeature` (`Phase 7-C`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

/// GPU-packed projected OBB decal matching `deferred_decal.comp` byte-for-byte (`96B`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[repr(C)]
pub struct DeferredDecalGpu {
    pub inv_world_cam_rel: [[f32; 4]; 4],
    pub color_opacity: [f32; 4],
    pub pbr_blend: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<DeferredDecalGpu>() == 96);

impl DeferredDecalGpu {
    /// Builds a uniform/non-uniform axis-aligned projected box decal in camera-relative space.
    #[allow(clippy::too_many_arguments)]
    pub fn axis_aligned(
        center_cam_rel: [f32; 3],
        half_extents: [f32; 3],
        color_rgb: [f32; 3],
        opacity: f32,
        roughness: f32,
        metallic: f32,
        blend_mode: u32,
        normal_fade: f32,
    ) -> Self {
        let sx = 0.5 / half_extents[0].max(0.05);
        let sy = 0.5 / half_extents[1].max(0.05);
        let sz = 0.5 / half_extents[2].max(0.05);
        let tx = -center_cam_rel[0] * sx;
        let ty = -center_cam_rel[1] * sy;
        let tz = -center_cam_rel[2] * sz;
        Self {
            // Column-major affine matrix mapping cam-rel world pos -> decal local [-0.5, 0.5]^3
            inv_world_cam_rel: [
                [sx, 0.0, 0.0, 0.0],
                [0.0, sy, 0.0, 0.0],
                [0.0, 0.0, sz, 0.0],
                [tx, ty, tz, 1.0],
            ],
            color_opacity: [color_rgb[0], color_rgb[1], color_rgb[2], opacity],
            pbr_blend: [roughness, metallic, blend_mode as f32, normal_fade],
        }
    }
}

#[derive(Clone, Debug)]
pub struct DeferredDecalFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub active_decal_count: u32,
}

impl RenderFeature for DeferredDecalFeature {
    fn id(&self) -> &'static str {
        "deferred_decals"
    }
    fn enabled(&self) -> bool {
        self.enabled && self.active_decal_count > 0
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let depth = graph.get_or_create_resource(
            "scene_depth_rev_z",
            RgResourceKind::DepthAttachment,
            self.width,
            self.height,
            true,
        );
        let alb = graph.get_or_create_resource(
            "gbuf_rt0_albedo",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            true,
        );
        let mat = graph.get_or_create_resource(
            "gbuf_rt1_material",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            true,
        );
        let nrm = graph.get_or_create_resource(
            "gbuf_rt2_normal",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            true,
        );
        builder.read(depth, RgUsage::ReadSampled);
        builder.read(nrm, RgUsage::ReadSampled);
        builder.write(alb, RgUsage::WriteStorage);
        builder.write(mat, RgUsage::WriteStorage);
    }
}
