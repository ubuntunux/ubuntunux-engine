//! Reversed-Z Physical `Bokeh Depth of Field` `RenderFeature` (`Phase 7-E`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BokehDofConfig {
    pub enabled: bool,
    /// `<= 0.0` triggers center-weighted autofocus; `> 0.0` sets manual Reversed-Z focus depth.
    pub focus_depth_rev_z: f32,
    pub coc_scale: f32,
    pub max_radius_px: f32,
}

impl Default for BokehDofConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            focus_depth_rev_z: 0.0,
            coc_scale: 28.0,
            max_radius_px: 8.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PhysicalBokehDofFeature {
    pub width: u32,
    pub height: u32,
    pub config: BokehDofConfig,
}

impl Default for PhysicalBokehDofFeature {
    fn default() -> Self {
        Self {
            width: 640,
            height: 360,
            config: BokehDofConfig::default(),
        }
    }
}

impl RenderFeature for PhysicalBokehDofFeature {
    fn id(&self) -> &'static str {
        "physical_bokeh_dof"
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
