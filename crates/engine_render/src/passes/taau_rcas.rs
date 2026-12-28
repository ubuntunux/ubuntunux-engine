//! `TAAU + HDR-Safe RCAS` Temporal Super-Resolution `RenderFeature` (`Phase 7-E`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaauRcasConfig {
    pub enabled: bool,
    pub history_weight: f32,
    pub rcas_sharpness: f32,
    pub reset_history: bool,
}

impl Default for TaauRcasConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            history_weight: 0.78,
            rcas_sharpness: 0.65,
            reset_history: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TaauRcasFeature {
    pub display_width: u32,
    pub display_height: u32,
    pub config: TaauRcasConfig,
}

impl Default for TaauRcasFeature {
    fn default() -> Self {
        Self {
            display_width: 640,
            display_height: 360,
            config: TaauRcasConfig::default(),
        }
    }
}

impl RenderFeature for TaauRcasFeature {
    fn id(&self) -> &'static str {
        "taau_rcas_upscaler"
    }
    fn enabled(&self) -> bool {
        self.config.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.config.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let out = graph.get_or_create_resource(
            "hdr_display_taau",
            RgResourceKind::StorageImage,
            self.display_width,
            self.display_height,
            false,
        );
        builder.write(out, RgUsage::WriteStorage);
    }
}
