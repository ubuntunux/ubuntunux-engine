//! Multi-Light Deferred PBR Composite `RenderFeature` & GPU structs (`Phase 7-C`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

/// Dynamic point or spot light matching `deferred_lighting.comp` (`48B`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[repr(C)]
pub struct LightDataGpu {
    pub position_radius: [f32; 4],
    pub color_intensity: [f32; 4],
    pub dir_type: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<LightDataGpu>() == 48);

/// Uniform block consumed by `deferred_lighting.comp` (`240B`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[repr(C)]
pub struct DeferredLightingUniform {
    pub view_proj_cam_rel: [[f32; 4]; 4],
    pub inv_view_proj_cam_rel: [[f32; 4]; 4],
    pub sun_dir_intensity: [f32; 4],
    pub sun_color_exposure: [f32; 4],
    pub moon_dir_intensity: [f32; 4],
    pub moon_color_ibl: [f32; 4],
    pub screen_size_inv: [f32; 4],
    pub gi_flags: [f32; 4],
    pub light_count: u32,
    pub enable_contact_shadow: u32,
    pub debug_view: u32,
    pub pad: u32,
}
const _: () = assert!(std::mem::size_of::<DeferredLightingUniform>() == 240);

#[derive(Clone, Debug)]
pub struct DeferredLightingFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub ddgi_lite_enabled: bool,
    pub ray_query_enabled: bool,
}

impl RenderFeature for DeferredLightingFeature {
    fn id(&self) -> &'static str {
        "deferred_lighting_composite"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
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
        let depth = graph.get_or_create_resource(
            "scene_depth_rev_z",
            RgResourceKind::DepthAttachment,
            self.width,
            self.height,
            true,
        );
        let gtao = graph.get_or_create_resource(
            "gtao_bent_normal",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            true,
        );
        let ssr = graph.get_or_create_resource(
            "ssr_reflection",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            true,
        );
        let ssgi = graph.get_or_create_resource(
            "ssgi_bounce",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            true,
        );
        let lit = graph.get_or_create_resource(
            "hdr_color",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            true,
        );
        builder.read(alb, RgUsage::ReadSampled);
        builder.read(mat, RgUsage::ReadSampled);
        builder.read(nrm, RgUsage::ReadSampled);
        builder.read(depth, RgUsage::ReadSampled);
        builder.read(gtao, RgUsage::ReadSampled);
        builder.read(ssr, RgUsage::ReadSampled);
        builder.read(ssgi, RgUsage::ReadSampled);
        builder.write(lit, RgUsage::WriteStorage);
    }
}
