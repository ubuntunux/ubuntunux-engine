//! 3D Froxel Volumetric Fog (`inject` + `integrate`) `RenderFeature` (`Phase 7-D`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FroxelFogConfig {
    pub grid_dims: [u32; 3],
    pub density: f32,
    pub anisotropy_g: f32,
    pub height_falloff: f32,
    pub far_m: f32,
    pub extinction_scale: f32,
    pub sun_color: [f32; 3],
    pub enabled: bool,
}

impl Default for FroxelFogConfig {
    fn default() -> Self {
        Self {
            grid_dims: [80, 45, 32],
            density: 0.014,
            anisotropy_g: 0.62,
            height_falloff: 2.0,
            far_m: 105.0,
            extinction_scale: 1.0,
            sun_color: [1.0, 0.90, 0.74],
            enabled: true,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FroxelVolumetricFogFeature {
    pub config: FroxelFogConfig,
}

impl RenderFeature for FroxelVolumetricFogFeature {
    fn id(&self) -> &'static str {
        "froxel_volumetric_fog_3d"
    }
    fn enabled(&self) -> bool {
        self.config.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.config.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let raw = graph.get_or_create_resource(
            "froxel_raw_3d",
            RgResourceKind::StorageImage,
            self.config.grid_dims[0],
            self.config.grid_dims[1],
            false,
        );
        let integ = graph.get_or_create_resource(
            "froxel_integrated_3d",
            RgResourceKind::StorageImage,
            self.config.grid_dims[0],
            self.config.grid_dims[1],
            false,
        );
        builder.write(raw, RgUsage::WriteStorage);
        builder.write(integ, RgUsage::WriteStorage);
    }
}
