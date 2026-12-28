//! Compute Bruneton Precomputed Atmosphere `RenderFeature` & presets (`Phase 7-D`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

/// Real-time atmosphere parameters shared with `studio_web` tuning sliders.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AtmosphereParams {
    pub rayleigh_scale: [f32; 3],
    pub rayleigh_height_km: f32,
    pub mie_scale: [f32; 3],
    pub mie_height_km: f32,
    pub mie_g: f32,
    pub ozone_scale: f32,
    pub planet_radius_km: f32,
    pub atmosphere_radius_km: f32,
    pub ground_albedo: f32,
    pub sun_dir: [f32; 3],
    pub sun_intensity: f32,
    pub moon_dir: [f32; 3],
    pub moon_intensity: f32,
    pub cloud_coverage: f32,
    pub aerial_perspective_scale: f32,
    pub exposure: f32,
}

impl AtmosphereParams {
    pub fn day() -> Self {
        Self {
            rayleigh_scale: [0.0058, 0.0135, 0.0331],
            rayleigh_height_km: 8.0,
            mie_scale: [0.0040, 0.0040, 0.0040],
            mie_height_km: 1.2,
            mie_g: 0.76,
            ozone_scale: 1.0,
            planet_radius_km: 6360.0,
            atmosphere_radius_km: 6420.0,
            ground_albedo: 0.25,
            sun_dir: [0.35, 0.56, 0.75],
            sun_intensity: 1.25,
            moon_dir: [-0.45, -0.35, -0.82],
            moon_intensity: 0.10,
            cloud_coverage: 0.45,
            aerial_perspective_scale: 0.005,
            exposure: 1.05,
        }
    }

    pub fn twilight() -> Self {
        Self {
            sun_dir: [0.58, 0.04, 0.81],
            sun_intensity: 0.85,
            moon_dir: [-0.52, 0.44, 0.73],
            moon_intensity: 0.50,
            cloud_coverage: 0.60,
            aerial_perspective_scale: 0.009,
            exposure: 0.62,
            ..Self::day()
        }
    }

    pub fn night() -> Self {
        Self {
            sun_dir: [0.35, -0.42, 0.84],
            sun_intensity: 0.04,
            moon_dir: [-0.28, 0.36, 0.89],
            moon_intensity: 1.35,
            cloud_coverage: 0.25,
            aerial_perspective_scale: 0.007,
            exposure: 1.25,
            ..Self::day()
        }
    }
}

#[derive(Clone, Debug)]
pub struct BrunetonAtmosphereFeature {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub params: AtmosphereParams,
}

impl Default for BrunetonAtmosphereFeature {
    fn default() -> Self {
        Self {
            enabled: true,
            width: 640,
            height: 360,
            params: AtmosphereParams::day(),
        }
    }
}

impl RenderFeature for BrunetonAtmosphereFeature {
    fn id(&self) -> &'static str {
        "bruneton_atmosphere_sky"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let trans = graph.get_or_create_resource(
            "atmo_transmittance_lut",
            RgResourceKind::StorageImage,
            256,
            64,
            false,
        );
        let irr = graph.get_or_create_resource(
            "atmo_irradiance_lut",
            RgResourceKind::StorageImage,
            64,
            16,
            false,
        );
        let scat = graph.get_or_create_resource(
            "atmo_scattering_lut",
            RgResourceKind::StorageImage,
            32,
            32,
            false,
        );
        let hdr = graph.get_or_create_resource(
            "hdr_color",
            RgResourceKind::StorageImage,
            self.width,
            self.height,
            true,
        );
        builder.write(trans, RgUsage::WriteStorage);
        builder.write(irr, RgUsage::WriteStorage);
        builder.write(scat, RgUsage::WriteStorage);
        builder.write(hdr, RgUsage::WriteStorage);
    }
}
