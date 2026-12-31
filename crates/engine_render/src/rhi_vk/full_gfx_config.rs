//! Quality presets, surface archetype routing, live AOV debug view enums, and
//! runtime telemetry types for `FullGraphicsRuntime` (`StoneAge Ultra` parity).

use crate::passes::{ColorGradeLutPreset, TonemapOperator};
use serde::{Deserialize, Serialize};

/// Quality preset levels matching `StoneAge`'s `RenderQualityLevel` table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderQualityPreset {
    Low,
    Medium,
    High,
    #[default]
    Ultra,
}

/// Real-time full-screen AOV debug view selector (`aov_inspector.comp` / `deferred_lighting`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum AovDebugView {
    #[default]
    Final = 0,
    Albedo = 1,
    Normal = 2,
    RoughnessMetallic = 3,
    Velocity = 4,
    Depth = 5,
    HiZ = 6,
    CsmCascade0 = 7,
    DpsmAtlas = 8,
    GtaoBentNormal = 9,
    Ssr = 10,
    Ssgi = 11,
    OceanIfftDisp = 12,
    FroxelFog = 13,
    Bloom = 14,
}

impl AovDebugView {
    pub const ALL: [Self; 15] = [
        Self::Final,
        Self::Albedo,
        Self::Normal,
        Self::RoughnessMetallic,
        Self::Velocity,
        Self::Depth,
        Self::HiZ,
        Self::CsmCascade0,
        Self::DpsmAtlas,
        Self::GtaoBentNormal,
        Self::Ssr,
        Self::Ssgi,
        Self::OceanIfftDisp,
        Self::FroxelFog,
        Self::Bloom,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Final => "Final",
            Self::Albedo => "Albedo",
            Self::Normal => "Normal",
            Self::RoughnessMetallic => "Rough/Metal",
            Self::Velocity => "Velocity",
            Self::Depth => "Depth (Rev-Z)",
            Self::HiZ => "Hi-Z Pyramid",
            Self::CsmCascade0 => "CSM Cascade 0",
            Self::DpsmAtlas => "DPSM Atlas",
            Self::GtaoBentNormal => "GTAO + BentN",
            Self::Ssr => "SSR",
            Self::Ssgi => "SSGI",
            Self::OceanIfftDisp => "IFFT Ocean Disp",
            Self::FroxelFog => "Froxel Fog",
            Self::Bloom => "Bloom",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&v| v == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn from_cli_name(name: &str) -> Option<Self> {
        let key = name.trim().to_ascii_lowercase().replace('-', "_");
        match key.as_str() {
            "final" | "off" | "none" => Some(Self::Final),
            "albedo" => Some(Self::Albedo),
            "normal" => Some(Self::Normal),
            "rough" | "roughness" | "roughness_metallic" | "orm" => Some(Self::RoughnessMetallic),
            "velocity" | "vel" | "motion" => Some(Self::Velocity),
            "depth" => Some(Self::Depth),
            "hiz" | "hi_z" => Some(Self::HiZ),
            "csm" | "csm0" | "csm_cascade0" | "shadow" => Some(Self::CsmCascade0),
            "dpsm" | "dpsm_atlas" => Some(Self::DpsmAtlas),
            "gtao" | "ao" | "gtao_bent_normal" => Some(Self::GtaoBentNormal),
            "ssr" => Some(Self::Ssr),
            "ssgi" => Some(Self::Ssgi),
            "ocean" | "ifft" | "ocean_ifft_disp" => Some(Self::OceanIfftDisp),
            "froxel" | "fog" | "froxel_fog" => Some(Self::FroxelFog),
            "bloom" => Some(Self::Bloom),
            _ => None,
        }
    }
}

/// Render-pipeline routing archetype for materials registered into `FullGraphicsRuntime`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[repr(usize)]
pub enum SurfaceArchetype {
    #[default]
    Standard = 0,
    Skinned = 1,
    CharacterFace = 2,
    FoliageWind = 3,
    LandscapeCdlod = 4,
    Triplanar = 5,
    WaterOcean = 6,
    TranslucentRefractive = 7,
}

impl SurfaceArchetype {
    pub const GBUFFER_COUNT: usize = 6;

    pub fn is_gbuffer_opaque(self) -> bool {
        (self as usize) < Self::GBUFFER_COUNT
    }
}

/// Complete real-time graphics configuration mirroring `StoneAge` `Ultra` options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FullGraphicsRuntimeConfig {
    pub quality: RenderQualityPreset,
    pub render_scale: f32,
    pub enable_hiz_occlusion: bool,
    pub csm_cascade_count: u32,
    pub enable_pcss: bool,
    pub enable_dpsm: bool,
    pub enable_contact_shadow: bool,
    pub enable_ocean: bool,
    pub enable_ocean_caustics: bool,
    pub enable_clouds: bool,
    pub enable_volumetric_fog: bool,
    pub enable_height_fog: bool,
    pub enable_gtao: bool,
    pub enable_ssr: bool,
    pub enable_ssgi: bool,
    pub enable_half_lambert: bool,
    pub enable_shadow_tint: bool,
    pub enable_rim_light: bool,
    pub enable_foliage_sss: bool,
    pub enable_bloom: bool,
    pub enable_god_rays: bool,
    pub enable_dof: bool,
    pub enable_motion_blur: bool,
    pub enable_auto_exposure: bool,
    pub enable_outline: bool,
    pub enable_retro_16bit: bool,
    pub tonemap: TonemapOperator,
    pub lut_preset: ColorGradeLutPreset,
    pub aov_debug_view: AovDebugView,
    pub wind_strength: f32,
    pub wind_dir: [f32; 2],
    pub rain_intensity: f32,
    pub cloud_coverage: f32,
    pub sea_level_y: f32,
    pub ocean_choppiness: f32,
    pub manual_exposure: f32,
    pub lut_strength: f32,
    pub focus_depth_rev_z: f32,
    #[serde(default)]
    pub wetness: f32,
    #[serde(default = "default_moon_phase")]
    pub moon_phase: f32,
    #[serde(default = "default_eclipse_progress")]
    pub eclipse_progress: f32,
    #[serde(default)]
    pub eclipse_totality: f32,
    #[serde(default = "default_fog_tint")]
    pub fog_tint: [f32; 3],
    #[serde(default = "default_fog_start_distance")]
    pub fog_start_distance: f32,
    #[serde(default = "default_ground_bounce")]
    pub ground_bounce_albedo: [f32; 3],
}

fn default_moon_phase() -> f32 {
    0.5
}
fn default_eclipse_progress() -> f32 {
    2.0
}
fn default_fog_tint() -> [f32; 3] {
    crate::rhi_vk::stoneage_ultra_constants::FOREST_FOG_TINT
}
fn default_fog_start_distance() -> f32 {
    crate::rhi_vk::stoneage_ultra_constants::FOREST_FOG_START_M
}
fn default_ground_bounce() -> [f32; 3] {
    crate::rhi_vk::stoneage_ultra_constants::FOREST_GROUND_BOUNCE
}

impl Default for FullGraphicsRuntimeConfig {
    fn default() -> Self {
        Self::ultra()
    }
}

impl FullGraphicsRuntimeConfig {
    /// Highest-fidelity `StoneAge Ultra` parity preset (`1.0x` native 3D, all features active).
    pub fn ultra() -> Self {
        Self {
            quality: RenderQualityPreset::Ultra,
            render_scale: 1.0,
            enable_hiz_occlusion: true,
            csm_cascade_count: 4,
            enable_pcss: true,
            enable_dpsm: true,
            enable_contact_shadow: true,
            enable_ocean: true,
            enable_ocean_caustics: true,
            enable_clouds: true,
            enable_volumetric_fog: true,
            enable_height_fog: true,
            enable_gtao: true,
            enable_ssr: true,
            enable_ssgi: true,
            enable_half_lambert: true,
            enable_shadow_tint: true,
            enable_rim_light: true,
            enable_foliage_sss: true,
            enable_bloom: true,
            enable_god_rays: true,
            enable_dof: true,
            enable_motion_blur: true,
            enable_auto_exposure: true,
            enable_outline: false,
            enable_retro_16bit: false,
            tonemap: TonemapOperator::AgxPunchy,
            lut_preset: ColorGradeLutPreset::Neutral,
            aov_debug_view: AovDebugView::Final,
            wind_strength: crate::rhi_vk::stoneage_ultra_constants::FOREST_WIND_STRENGTH,
            wind_dir: crate::rhi_vk::stoneage_ultra_constants::FOREST_WIND_DIR,
            rain_intensity: 0.0,
            cloud_coverage: crate::rhi_vk::stoneage_ultra_constants::FOREST_CLOUD_COVERAGE,
            sea_level_y: 0.0,
            ocean_choppiness: crate::rhi_vk::stoneage_ultra_constants::OCEAN_CASCADE_CHOPPINESS[2],
            manual_exposure: crate::rhi_vk::stoneage_ultra_constants::MANUAL_EXPOSURE_ULTRA,
            lut_strength: 0.0,
            focus_depth_rev_z: 0.0,
            wetness: 0.0,
            moon_phase: 0.5,
            eclipse_progress: 2.0,
            eclipse_totality: 0.0,
            fog_tint: crate::rhi_vk::stoneage_ultra_constants::FOREST_FOG_TINT,
            fog_start_distance: crate::rhi_vk::stoneage_ultra_constants::FOREST_FOG_START_M,
            ground_bounce_albedo: crate::rhi_vk::stoneage_ultra_constants::FOREST_GROUND_BOUNCE,
        }
    }

    pub fn from_preset(preset: RenderQualityPreset) -> Self {
        let mut cfg = Self::ultra();
        cfg.quality = preset;
        match preset {
            RenderQualityPreset::Ultra => {}
            RenderQualityPreset::High => {
                cfg.csm_cascade_count = 3;
                cfg.enable_ssgi = false;
            }
            RenderQualityPreset::Medium => {
                cfg.csm_cascade_count = 2;
                cfg.enable_pcss = false;
                cfg.enable_contact_shadow = false;
                cfg.enable_gtao = false;
                cfg.enable_ssr = false;
                cfg.enable_ssgi = false;
                cfg.enable_volumetric_fog = false;
                cfg.enable_dof = false;
            }
            RenderQualityPreset::Low => {
                cfg.render_scale = 0.67;
                cfg.csm_cascade_count = 1;
                cfg.enable_pcss = false;
                cfg.enable_dpsm = false;
                cfg.enable_contact_shadow = false;
                cfg.enable_ocean_caustics = false;
                cfg.enable_clouds = false;
                cfg.enable_volumetric_fog = false;
                cfg.enable_gtao = false;
                cfg.enable_ssr = false;
                cfg.enable_ssgi = false;
                cfg.enable_bloom = false;
                cfg.enable_god_rays = false;
                cfg.enable_dof = false;
                cfg.enable_motion_blur = false;
            }
        }
        cfg
    }
}

/// Per-frame telemetry emitted by `FullGraphicsRuntime` for HUD & verification gates.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FullGraphicsFrameStats {
    pub internal_extent: [u32; 2],
    pub display_extent: [u32; 2],
    pub render_scale: f32,
    pub total_instances: u32,
    pub visible_instances: u32,
    pub hiz_culled_instances: u32,
    pub pass2_recovered_instances: u32,
    pub water_draws: u32,
    pub translucent_draws: u32,
    pub archetype_counts: [u32; SurfaceArchetype::GBUFFER_COUNT],
    pub total_gpu_ms: f64,
}
