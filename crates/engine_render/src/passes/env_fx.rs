//! Landscape/Grass, FFT Ocean, Character Face/FX, DynamicSurface, Optional 3DGS & Look-Dev PostFX.

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};

#[derive(Clone, Debug)]
pub struct LandscapeGrassFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
}

impl RenderFeature for LandscapeGrassFeature {
    fn id(&self) -> &'static str {
        "landscape_cdlod_grass"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let color = graph.get_or_create_resource(
            "hdr_color",
            RgResourceKind::ColorAttachment,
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
        builder.write(color, RgUsage::WriteColor);
        builder.write(depth, RgUsage::WriteDepth);
    }
}

#[derive(Clone, Debug)]
pub struct FftOceanFeature {
    pub enabled: bool,
    pub grid_size: u32,
}

impl RenderFeature for FftOceanFeature {
    fn id(&self) -> &'static str {
        "fft_ocean_rain_ripples"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let disp = graph.get_or_create_resource(
            "ocean_displacement_map",
            RgResourceKind::StorageImage,
            self.grid_size,
            self.grid_size,
            true,
        );
        builder.write(disp, RgUsage::WriteStorage);
    }
}

#[derive(Clone, Debug)]
pub struct CharacterFaceFxFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
}

impl RenderFeature for CharacterFaceFxFeature {
    fn id(&self) -> &'static str {
        "character_face_stylized_fx"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let color = graph.get_or_create_resource(
            "hdr_color",
            RgResourceKind::ColorAttachment,
            self.width,
            self.height,
            true,
        );
        builder.write(color, RgUsage::WriteColor);
    }
}

/// On-demand offscreen stamp pass (e.g., `CaveMural` / scorch mark decals).
#[derive(Clone, Debug)]
pub struct DynamicSurfaceFeature {
    pub enabled: bool,
    pub target_size: u32,
}

impl RenderFeature for DynamicSurfaceFeature {
    fn id(&self) -> &'static str {
        "dynamic_surface_stamp"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let rt = graph.get_or_create_resource(
            "dynamic_surface_rt",
            RgResourceKind::ColorAttachment,
            self.target_size,
            self.target_size,
            false,
        );
        builder.write(rt, RgUsage::WriteColor);
    }
}

/// Optional depth-sharing 3D Gaussian Splatting RenderGraph node (`ADR-008`).
#[derive(Clone, Debug)]
pub struct GaussianSplatFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
}

impl RenderFeature for GaussianSplatFeature {
    fn id(&self) -> &'static str {
        "gaussian_splat_optional"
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
        let color = graph.get_or_create_resource(
            "hdr_color",
            RgResourceKind::ColorAttachment,
            self.width,
            self.height,
            true,
        );
        builder.read(depth, RgUsage::ReadSampled);
        builder.write(color, RgUsage::WriteColor);
    }
}

/// Computes Reverse-Z Circle-of-Confusion radius for Depth-of-Field post-processing.
#[inline]
pub fn coc_from_reverse_z(depth_rev_z: f32, focus_depth_rev_z: f32, aperture: f32) -> f32 {
    if aperture <= 0.0001 {
        return 0.0;
    }
    ((depth_rev_z - focus_depth_rev_z).abs() * aperture * 24.0).clamp(0.0, 1.0)
}

#[derive(Clone, Debug)]
pub struct LookDevPostFxFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
}

impl RenderFeature for LookDevPostFxFeature {
    fn id(&self) -> &'static str {
        "lookdev_postfx"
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
        let out = graph.get_or_create_resource(
            "ldr_output",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            false,
        );
        builder.read(hdr, RgUsage::ReadStorage);
        builder.write(out, RgUsage::WriteStorage);
    }
}
