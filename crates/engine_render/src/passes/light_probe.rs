//! Dynamic Cubemap IBL Probe Scheduler (`blend` → `convolve` → `prefilter`) `RenderFeature` (`Phase 7-C`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

/// Amortized scheduler that blends day/twilight skies and triggers irradiance/prefilter updates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightProbeScheduler {
    pub blend_ratio: f32,
    pub last_convolved_ratio: f32,
    pub update_threshold: f32,
    pub frames_since_update: u32,
    pub force_update: bool,
}

impl Default for LightProbeScheduler {
    fn default() -> Self {
        Self {
            blend_ratio: 0.0,
            last_convolved_ratio: -1.0,
            update_threshold: 0.02,
            frames_since_update: 0,
            force_update: true,
        }
    }
}

impl LightProbeScheduler {
    pub fn should_rebuild(&self, next_blend_ratio: f32) -> bool {
        self.force_update
            || (next_blend_ratio.clamp(0.0, 1.0) - self.last_convolved_ratio).abs()
                >= self.update_threshold
    }

    pub fn mark_rebuilt(&mut self, blend_ratio: f32) {
        let r = blend_ratio.clamp(0.0, 1.0);
        self.blend_ratio = r;
        self.last_convolved_ratio = r;
        self.frames_since_update = 0;
        self.force_update = false;
    }

    pub fn tick_skipped(&mut self) {
        self.frames_since_update = self.frames_since_update.saturating_add(1);
    }
}

#[derive(Clone, Debug)]
pub struct DynamicLightProbeFeature {
    pub enabled: bool,
    pub env_size: u32,
    pub irradiance_size: u32,
    pub prefilter_size: u32,
}

impl Default for DynamicLightProbeFeature {
    fn default() -> Self {
        Self {
            enabled: true,
            env_size: 64,
            irradiance_size: 32,
            prefilter_size: 64,
        }
    }
}

impl RenderFeature for DynamicLightProbeFeature {
    fn id(&self) -> &'static str {
        "dynamic_light_probe_ibl"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let env = graph.get_or_create_resource(
            "ibl_env_cubemap",
            RgResourceKind::StorageImage,
            self.env_size,
            self.env_size,
            false,
        );
        let irr = graph.get_or_create_resource(
            "ibl_irradiance_cubemap",
            RgResourceKind::StorageImage,
            self.irradiance_size,
            self.irradiance_size,
            false,
        );
        let pref = graph.get_or_create_resource(
            "ibl_prefilter_cubemap",
            RgResourceKind::StorageImage,
            self.prefilter_size,
            self.prefilter_size,
            false,
        );
        builder.write(env, RgUsage::WriteStorage);
        builder.write(irr, RgUsage::WriteStorage);
        builder.write(pref, RgUsage::WriteStorage);
    }
}
