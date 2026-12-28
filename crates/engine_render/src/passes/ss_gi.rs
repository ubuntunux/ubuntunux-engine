//! Compute GTAO/Bent-Normal, SSR, and 1-Bounce SSGI `RenderFeature` (`Phase 7-C`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenSpaceGiConfig {
    pub gtao_radius_m: f32,
    pub gtao_power: f32,
    pub gtao_bias: f32,
    pub ssr_max_distance_m: f32,
    pub ssr_thickness_m: f32,
    pub ssr_roughness_cutoff: f32,
    pub ssr_intensity: f32,
    pub ssgi_radius_m: f32,
    pub ssgi_intensity: f32,
    pub ssgi_thickness_m: f32,
}

impl Default for ScreenSpaceGiConfig {
    fn default() -> Self {
        Self {
            gtao_radius_m: 1.8,
            gtao_power: 1.5,
            gtao_bias: 0.08,
            ssr_max_distance_m: 24.0,
            ssr_thickness_m: 0.65,
            ssr_roughness_cutoff: 0.68,
            ssr_intensity: 0.85,
            ssgi_radius_m: 3.6,
            ssgi_intensity: 1.15,
            ssgi_thickness_m: 0.8,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScreenSpaceGiFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub config: ScreenSpaceGiConfig,
}

impl RenderFeature for ScreenSpaceGiFeature {
    fn id(&self) -> &'static str {
        "screen_space_gi_ao_ssr"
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
        let alb = graph.get_or_create_resource(
            "gbuf_rt0_albedo",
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
        builder.read(depth, RgUsage::ReadSampled);
        builder.read(alb, RgUsage::ReadSampled);
        builder.read(nrm, RgUsage::ReadSampled);
        builder.write(gtao, RgUsage::WriteStorage);
        builder.write(ssr, RgUsage::WriteStorage);
        builder.write(ssgi, RgUsage::WriteStorage);
    }
}
