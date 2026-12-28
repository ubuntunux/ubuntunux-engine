//! Procedural Stylized Flame / Aura / Energy-Shield Forward FX `RenderFeature` (`Phase 7-D`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StylizedFxConfig {
    pub wave_amplitude: f32,
    pub wave_frequency: f32,
    pub rim_intensity: f32,
}

impl Default for StylizedFxConfig {
    fn default() -> Self {
        Self {
            wave_amplitude: 0.08,
            wave_frequency: 6.5,
            rim_intensity: 1.4,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ForwardStylizedFxFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub config: StylizedFxConfig,
}

impl Default for ForwardStylizedFxFeature {
    fn default() -> Self {
        Self {
            enabled: true,
            width: 640,
            height: 360,
            config: StylizedFxConfig::default(),
        }
    }
}

impl RenderFeature for ForwardStylizedFxFeature {
    fn id(&self) -> &'static str {
        "forward_stylized_fx"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let hdr = graph.get_or_create_resource(
            "hdr_color",
            RgResourceKind::ColorAttachment,
            self.width,
            self.height,
            true,
        );
        builder.write(hdr, RgUsage::WriteColor);
    }
}
