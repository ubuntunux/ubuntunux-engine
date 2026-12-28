//! Velocity-Driven Directional `Motion Blur` `RenderFeature` (`Phase 7-E`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionBlurConfig {
    pub enabled: bool,
    pub strength: f32,
    pub max_radius_uv: f32,
}

impl Default for MotionBlurConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            strength: 1.6,
            max_radius_uv: 0.045,
        }
    }
}

#[derive(Clone, Debug)]
pub struct VelocityMotionBlurFeature {
    pub width: u32,
    pub height: u32,
    pub config: MotionBlurConfig,
}

impl Default for VelocityMotionBlurFeature {
    fn default() -> Self {
        Self {
            width: 640,
            height: 360,
            config: MotionBlurConfig::default(),
        }
    }
}

impl RenderFeature for VelocityMotionBlurFeature {
    fn id(&self) -> &'static str {
        "velocity_motion_blur"
    }
    fn enabled(&self) -> bool {
        self.config.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.config.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let hdr = graph.get_or_create_resource(
            "hdr_display_taau",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            false,
        );
        builder.write(hdr, RgUsage::WriteStorage);
    }
}
