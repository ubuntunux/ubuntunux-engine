//! Lighting, shadow, atmosphere, DDGI-lite, GTAO, and Froxel Volumetric `RenderFeature` nodes.

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use core_math::{Mat4, Vec3, look_at_lh, orthographic_lh_reverse_z_vk, safe_normalize};
use serde::{Deserialize, Serialize};

pub const CLUSTER_GRID_X: u32 = 16;
pub const CLUSTER_GRID_Y: u32 = 9;
pub const CLUSTER_GRID_Z: u32 = 24;

#[derive(Clone, Debug)]
pub struct HiZClusteredForwardFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
}

impl RenderFeature for HiZClusteredForwardFeature {
    fn id(&self) -> &'static str {
        "hiz_clustered_forward"
    }
    fn enabled(&self) -> bool {
        self.enabled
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
        let hiz = graph.get_or_create_resource(
            "hiz_pyramid",
            RgResourceKind::StorageImage,
            self.width / 2,
            self.height / 2,
            true,
        );
        let indirect = graph.get_or_create_resource(
            "indirect_draw_args",
            RgResourceKind::IndirectBuffer,
            1,
            1,
            true,
        );
        let color = graph.get_or_create_resource(
            "hdr_color",
            RgResourceKind::ColorAttachment,
            self.width,
            self.height,
            true,
        );
        let mv = graph.get_or_create_resource(
            "motion_vectors",
            RgResourceKind::MotionVector,
            self.width,
            self.height,
            true,
        );
        builder.write(depth, RgUsage::WriteDepth);
        builder.write(hiz, RgUsage::WriteStorage);
        builder.write(indirect, RgUsage::IndirectArgs);
        builder.write(color, RgUsage::WriteColor);
        builder.write(mv, RgUsage::WriteColor);
    }
}

/// 4-cascade CSM frustum splits + DPSM point-shadow matrix helper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShadowCascadeSplits {
    pub split_depths_m: [f32; 4],
    pub cascade_matrices: [[[f32; 4]; 4]; 4],
}

pub fn build_csm_cascades(sun_dir: Vec3, near: f32, far: f32, lambda: f32) -> ShadowCascadeSplits {
    let l = lambda.clamp(0.0, 1.0);
    let mut split_depths_m = [0.0_f32; 4];
    for (i, slot) in split_depths_m.iter_mut().enumerate() {
        let p = (i + 1) as f32 / 4.0;
        let log_s = near * (far / near.max(0.01)).powf(p);
        let uni_s = near + (far - near) * p;
        *slot = uni_s * (1.0 - l) + log_s * l;
    }
    let dir = safe_normalize(&sun_dir);
    let up = if dir.y.abs() > 0.9 {
        Vec3::z()
    } else {
        Vec3::y()
    };
    let mut cascade_matrices = [Mat4::identity().data.0; 4];
    for (i, &r) in split_depths_m.iter().enumerate() {
        let view = look_at_lh(&(dir * (r * 1.5)), &Vec3::zeros(), &up);
        let proj = orthographic_lh_reverse_z_vk(-r, r, -r, r, 0.1, r * 3.5);
        cascade_matrices[i] = (proj * view).data.0;
    }
    ShadowCascadeSplits {
        split_depths_m,
        cascade_matrices,
    }
}

#[derive(Clone, Debug)]
pub struct ShadowMapFeature {
    pub enabled: bool,
    pub atlas_size: u32,
}

impl RenderFeature for ShadowMapFeature {
    fn id(&self) -> &'static str {
        "csm_dpsm_shadows"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let shadow = graph.get_or_create_resource(
            "shadow_atlas_rev_z",
            RgResourceKind::DepthAttachment,
            self.atlas_size,
            self.atlas_size,
            true,
        );
        builder.write(shadow, RgUsage::WriteDepth);
    }
}

/// Rayleigh/Mie atmosphere probe supporting twilight/night ambient balancing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AtmosphereSkyProbe {
    pub zenith_rgb: [f32; 3],
    pub horizon_rgb: [f32; 3],
    pub ambient_ev: f32,
}

pub fn evaluate_atmosphere_probe(time_of_day_hours: f32, sun_elevation: f32) -> AtmosphereSkyProbe {
    let day_t = ((sun_elevation + 0.15) / 0.85).clamp(0.0, 1.0);
    let twilight = (1.0 - (sun_elevation.abs() * 3.5)).clamp(0.0, 1.0);
    let zenith_rgb = [
        0.04 + day_t * 0.20 + twilight * 0.14,
        0.06 + day_t * 0.36 + twilight * 0.08,
        0.14 + day_t * 0.62,
    ];
    let horizon_rgb = [
        0.10 + day_t * 0.55 + twilight * 0.38,
        0.12 + day_t * 0.62 + twilight * 0.16,
        0.20 + day_t * 0.68,
    ];
    let _ = time_of_day_hours;
    let ambient_ev = -1.2 + day_t * 2.2;
    AtmosphereSkyProbe {
        zenith_rgb,
        horizon_rgb,
        ambient_ev,
    }
}

#[derive(Clone, Debug)]
pub struct AtmosphereProbeFeature {
    pub enabled: bool,
}

impl RenderFeature for AtmosphereProbeFeature {
    fn id(&self) -> &'static str {
        "atmosphere_sky_probe"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let lut = graph.get_or_create_resource(
            "atmosphere_transmittance_lut",
            RgResourceKind::StorageImage,
            256,
            64,
            true,
        );
        builder.write(lut, RgUsage::WriteStorage);
    }
}

#[derive(Clone, Debug)]
pub struct DdgiGtaoFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
}

impl RenderFeature for DdgiGtaoFeature {
    fn id(&self) -> &'static str {
        "ddgi_lite_gtao"
    }
    fn enabled(&self) -> bool {
        self.enabled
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
        let probes = graph.get_or_create_resource(
            "ddgi_irradiance_probes",
            RgResourceKind::StorageImage,
            128,
            64,
            true,
        );
        let gtao = graph.get_or_create_resource(
            "gtao_bent_normal",
            RgResourceKind::StorageImage,
            self.width / 2,
            self.height / 2,
            true,
        );
        builder.read(depth, RgUsage::ReadSampled);
        builder.write(probes, RgUsage::WriteStorage);
        builder.write(gtao, RgUsage::WriteStorage);
    }
}

#[derive(Clone, Debug)]
pub struct FroxelVolumetricsFeature {
    pub enabled: bool,
    pub grid_dims: [u32; 3],
}

impl RenderFeature for FroxelVolumetricsFeature {
    fn id(&self) -> &'static str {
        "froxel_volumetrics"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let vol = graph.get_or_create_resource(
            "froxel_fog_volume",
            RgResourceKind::StorageImage,
            self.grid_dims[0],
            self.grid_dims[1],
            true,
        );
        let color =
            graph.get_or_create_resource("hdr_color", RgResourceKind::ColorAttachment, 1, 1, true);
        builder.write(vol, RgUsage::WriteStorage);
        builder.read(color, RgUsage::ReadSampled);
    }
}
