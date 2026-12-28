//! Karis + CoD Dual-Filter 5-Mip Tent `HDR Bloom` & Radial `God-Rays` `RenderFeature` (`Phase 7-E`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BloomGodRaysConfig {
    pub bloom_enabled: bool,
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
    pub god_rays_enabled: bool,
    pub sun_uv: [f32; 2],
    pub god_rays_density: f32,
    pub god_rays_decay: f32,
    pub god_rays_intensity: f32,
}

impl Default for BloomGodRaysConfig {
    fn default() -> Self {
        Self {
            bloom_enabled: false,
            bloom_threshold: 0.72,
            bloom_intensity: 0.85,
            god_rays_enabled: false,
            sun_uv: [0.72, 0.24],
            god_rays_density: 0.85,
            god_rays_decay: 0.93,
            god_rays_intensity: 0.75,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BloomGodRaysFeature {
    pub width: u32,
    pub height: u32,
    pub config: BloomGodRaysConfig,
}

impl Default for BloomGodRaysFeature {
    fn default() -> Self {
        Self {
            width: 640,
            height: 360,
            config: BloomGodRaysConfig::default(),
        }
    }
}

impl RenderFeature for BloomGodRaysFeature {
    fn id(&self) -> &'static str {
        "bloom_dual_filter_godrays"
    }
    fn enabled(&self) -> bool {
        self.config.bloom_enabled || self.config.god_rays_enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.config.bloom_enabled = enabled;
        self.config.god_rays_enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let bloom = graph.get_or_create_resource(
            "hdr_bloom_mip0",
            RgResourceKind::StorageImage,
            self.width / 2,
            self.height / 2,
            false,
        );
        let rays = graph.get_or_create_resource(
            "hdr_god_rays",
            RgResourceKind::StorageImage,
            self.width / 2,
            self.height / 2,
            false,
        );
        builder.write(bloom, RgUsage::WriteStorage);
        builder.write(rays, RgUsage::WriteStorage);
    }
}
