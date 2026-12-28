//! Camera-Relative Texel-Snapped CSM + DPSM Point-Shadow Atlas `RenderFeature` (`Phase 7-C`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use core_math::{Mat4, Vec3, look_at_lh, orthographic_lh_reverse_z_vk, safe_normalize};
use serde::{Deserialize, Serialize};

/// Texel-snapped cascade shadow map output in camera-relative space (prevents shimmering).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TexelSnappedCsmCascades {
    pub split_depths_m: [f32; 4],
    pub cascade_matrices: [[[f32; 4]; 4]; 4],
    pub world_texel_sizes: [f32; 4],
}

/// Computes 4 practical-split Reversed-Z CSM matrices with light-space texel snapping.
pub fn build_texel_snapped_csm_cascades(
    sun_dir: Vec3,
    camera_world_pos: Vec3,
    near: f32,
    far: f32,
    lambda: f32,
    cascade_resolution: u32,
) -> TexelSnappedCsmCascades {
    let l = lambda.clamp(0.0, 1.0);
    let res = cascade_resolution.max(64) as f32;
    let dir = safe_normalize(&sun_dir);
    let up = if dir.y.abs() > 0.9 {
        Vec3::z()
    } else {
        Vec3::y()
    };

    let mut split_depths_m = [0.0_f32; 4];
    let mut cascade_matrices = [Mat4::identity().data.0; 4];
    let mut world_texel_sizes = [0.0_f32; 4];

    for i in 0..4 {
        let p = (i + 1) as f32 / 4.0;
        let log_s = near * (far / near.max(0.01)).powf(p);
        let uni_s = near + (far - near) * p;
        let radius = uni_s * (1.0 - l) + log_s * l;
        split_depths_m[i] = radius;

        let texel_size = (radius * 2.0) / res;
        world_texel_sizes[i] = texel_size;

        // Build light basis anchored at origin (camera-relative), then snap camera offset to texels.
        let view_base = look_at_lh(&(dir * (radius * 1.5)), &Vec3::zeros(), &up);
        let cam_ls = view_base * camera_world_pos.push(0.0);
        let snapped_x = (cam_ls.x / texel_size).floor() * texel_size;
        let snapped_y = (cam_ls.y / texel_size).floor() * texel_size;
        let shift_x = snapped_x - cam_ls.x;
        let shift_y = snapped_y - cam_ls.y;

        let proj = orthographic_lh_reverse_z_vk(
            -radius + shift_x,
            radius + shift_x,
            -radius + shift_y,
            radius + shift_y,
            0.1,
            radius * 3.5,
        );
        cascade_matrices[i] = (proj * view_base).data.0;
    }

    TexelSnappedCsmCascades {
        split_depths_m,
        cascade_matrices,
        world_texel_sizes,
    }
}

/// Dual-Paraboloid Shadow Map (DPSM) atlas packing for local point lights.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DpsmShadowAtlasLayout {
    pub atlas_size: u32,
    pub tile_size: u32,
    pub max_lights: u32,
}

impl DpsmShadowAtlasLayout {
    pub fn new(atlas_size: u32, tile_size: u32) -> Self {
        let tile = tile_size.max(64).min(atlas_size.max(64));
        let cols = (atlas_size / tile).max(1);
        let rows = (atlas_size / tile).max(1);
        // Each point light occupies 2 tiles (front + back hemisphere paraboloids).
        let max_lights = (cols * rows) / 2;
        Self {
            atlas_size,
            tile_size: tile,
            max_lights,
        }
    }

    /// Returns `[x, y, w, h]` normalized atlas rect for `(light_idx, hemisphere)`.
    pub fn tile_uv_rect(&self, light_idx: u32, back_hemisphere: bool) -> Option<[f32; 4]> {
        if light_idx >= self.max_lights {
            return None;
        }
        let cols = (self.atlas_size / self.tile_size).max(1);
        let slot = light_idx * 2 + u32::from(back_hemisphere);
        let col = slot % cols;
        let row = slot / cols;
        let inv = self.tile_size as f32 / self.atlas_size as f32;
        Some([col as f32 * inv, row as f32 * inv, inv, inv])
    }
}

/// `RenderFeature` declaring CSM cascades, DPSM atlas, and screen-space contact shadow resources.
#[derive(Clone, Debug)]
pub struct ShadowCsmDpsmFeature {
    pub enabled: bool,
    pub csm_resolution: u32,
    pub dpsm_atlas_size: u32,
    pub contact_shadows_enabled: bool,
}

impl Default for ShadowCsmDpsmFeature {
    fn default() -> Self {
        Self {
            enabled: true,
            csm_resolution: 2048,
            dpsm_atlas_size: 1024,
            contact_shadows_enabled: true,
        }
    }
}

impl RenderFeature for ShadowCsmDpsmFeature {
    fn id(&self) -> &'static str {
        "shadow_csm_dpsm_contact"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let csm = graph.get_or_create_resource(
            "shadow_csm_atlas",
            RgResourceKind::DepthAttachment,
            self.csm_resolution,
            self.csm_resolution,
            false,
        );
        let dpsm = graph.get_or_create_resource(
            "shadow_dpsm_atlas",
            RgResourceKind::DepthAttachment,
            self.dpsm_atlas_size,
            self.dpsm_atlas_size,
            false,
        );
        builder.write(csm, RgUsage::WriteDepth);
        builder.write(dpsm, RgUsage::WriteDepth);
    }
}
