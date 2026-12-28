//! Shared-Memory Compute FFT Ocean & Unified `water_surface.slang` `RenderFeature` (`Phase 7-D`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaterSurfaceKind {
    InfiniteOcean,
    Lake,
    River,
    Waterfall,
    CavePool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OceanWaterConfig {
    pub grid_size: u32,
    pub wind_speed: f32,
    pub rain_intensity: f32,
    pub wind_dir: [f32; 2],
    pub patch_size_m: f32,
    pub choppiness: f32,
}

impl Default for OceanWaterConfig {
    fn default() -> Self {
        Self {
            grid_size: 128,
            wind_speed: 6.5,
            rain_intensity: 0.35,
            wind_dir: [0.8, 0.6],
            patch_size_m: 32.0,
            choppiness: 1.1,
        }
    }
}

#[derive(Clone, Debug)]
pub struct OceanWaterFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub config: OceanWaterConfig,
}

impl Default for OceanWaterFeature {
    fn default() -> Self {
        Self {
            enabled: true,
            width: 640,
            height: 360,
            config: OceanWaterConfig::default(),
        }
    }
}

impl RenderFeature for OceanWaterFeature {
    fn id(&self) -> &'static str {
        "fft_ocean_unified_water"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let disp = graph.get_or_create_resource(
            "ocean_disp_foam",
            RgResourceKind::StorageImage,
            self.config.grid_size,
            self.config.grid_size,
            false,
        );
        let hdr = graph.get_or_create_resource(
            "hdr_color",
            RgResourceKind::ColorAttachment,
            self.width,
            self.height,
            true,
        );
        builder.write(disp, RgUsage::WriteStorage);
        builder.write(hdr, RgUsage::WriteColor);
    }
}
