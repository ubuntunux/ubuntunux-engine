//! Modular Phase 3 `RenderFeature` pass library & standard `RenderGraph` builder.

pub mod aov_inspector;
pub mod atmosphere;
pub mod bloom_godrays;
pub mod bokeh_dof;
pub mod debug_wire;
pub mod decal;
pub mod deferred_light;
pub mod dynamic_surface;
pub mod env_fx;
pub mod froxel_fog;
pub mod light_probe;
pub mod lighting;
pub mod motion_blur;
pub mod ocean_water;
pub mod particles_fx;
pub mod shadow_csm;
pub mod ss_gi;
pub mod stylized_fx;
pub mod taau_rcas;
pub mod tonemap_grade;
pub mod ui_overlay;

pub use aov_inspector::{
    AovChannelMode, AovInspectConfig, AovInspectorFeature, AovPushConstants, AovTargetInfo,
    AovViewType,
};
pub use atmosphere::{AtmosphereParams, BrunetonAtmosphereFeature};
pub use bloom_godrays::{BloomGodRaysConfig, BloomGodRaysFeature};
pub use bokeh_dof::{BokehDofConfig, PhysicalBokehDofFeature};
pub use debug_wire::{DebugWireFeature, DebugWireVertex, build_debug_wire_vertices};
pub use decal::{DeferredDecalFeature, DeferredDecalGpu};
pub use deferred_light::{DeferredLightingFeature, DeferredLightingUniform, LightDataGpu};
pub use dynamic_surface::{DynamicSurfaceStampFeature, DynamicSurfaceStampRequest};
pub use froxel_fog::{FroxelFogConfig, FroxelVolumetricFogFeature};
pub use light_probe::{DynamicLightProbeFeature, LightProbeScheduler};
pub use motion_blur::{MotionBlurConfig, VelocityMotionBlurFeature};
pub use ocean_water::{OceanWaterConfig, OceanWaterFeature, WaterSurfaceKind};
pub use particles_fx::{
    FxTranslucentPushConstants, FxVertex, GpuParticleState, ParticleSimPushConstants,
    ParticlesFxFeature, build_initial_gpu_particles, build_ribbon_trail_vertices,
};
pub use shadow_csm::{
    DpsmShadowAtlasLayout, ShadowCsmDpsmFeature, TexelSnappedCsmCascades,
    build_texel_snapped_csm_cascades,
};
pub use ss_gi::{ScreenSpaceGiConfig, ScreenSpaceGiFeature};
pub use stylized_fx::{ForwardStylizedFxFeature, StylizedFxConfig};
pub use taau_rcas::{TaauRcasConfig, TaauRcasFeature};
pub use tonemap_grade::{
    ColorGradeLutPreset, Retro16BitConfig, Retro16BitFeature, StylizedOutlineConfig,
    StylizedOutlineFeature, TonemapGradeConfig, TonemapGradeFeature, TonemapOperator,
    build_color_grade_lut32_rgba16f,
};
pub use ui_overlay::{
    HudTextLabel, UiOverlayFeature, build_ui_and_text_overlay_mesh, stamp_white_pixel_corner,
};

pub use env_fx::{
    CharacterFaceFxFeature, DynamicSurfaceFeature, FftOceanFeature, GaussianSplatFeature,
    LandscapeGrassFeature, LookDevPostFxFeature, coc_from_reverse_z,
};
pub use lighting::{
    AtmosphereProbeFeature, AtmosphereSkyProbe, CLUSTER_GRID_X, CLUSTER_GRID_Y, CLUSTER_GRID_Z,
    DdgiGtaoFeature, FroxelVolumetricsFeature, HiZClusteredForwardFeature, ShadowCascadeSplits,
    ShadowMapFeature, build_csm_cascades, evaluate_atmosphere_probe,
};

use crate::render_graph::RenderGraph;

#[derive(Clone, Debug)]
pub struct StandardGraphConfig {
    pub width: u32,
    pub height: u32,
    pub enable_ocean: bool,
    pub enable_dynamic_surface: bool,
    pub enable_gaussian_splat: bool,
    pub enable_froxel_volumetrics: bool,
}

impl Default for StandardGraphConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            enable_ocean: true,
            enable_dynamic_surface: false,
            enable_gaussian_splat: false,
            enable_froxel_volumetrics: true,
        }
    }
}

/// Builds the full Phase 3 declarative `RenderGraph` with automatic `Synchronization2` barriers.
pub fn build_standard_render_graph(cfg: &StandardGraphConfig) -> RenderGraph {
    let mut g = RenderGraph::new();
    g.add_feature(AtmosphereProbeFeature { enabled: true });
    g.add_feature(ShadowMapFeature {
        enabled: true,
        atlas_size: 2048,
    });
    g.add_feature(HiZClusteredForwardFeature {
        enabled: true,
        width: cfg.width,
        height: cfg.height,
    });
    g.add_feature(DdgiGtaoFeature {
        enabled: true,
        width: cfg.width,
        height: cfg.height,
    });
    g.add_feature(LandscapeGrassFeature {
        enabled: true,
        width: cfg.width,
        height: cfg.height,
    });
    g.add_feature(FftOceanFeature {
        enabled: cfg.enable_ocean,
        grid_size: 256,
    });
    g.add_feature(CharacterFaceFxFeature {
        enabled: true,
        width: cfg.width,
        height: cfg.height,
    });
    g.add_feature(DynamicSurfaceFeature {
        enabled: cfg.enable_dynamic_surface,
        target_size: 512,
    });
    g.add_feature(GaussianSplatFeature {
        enabled: cfg.enable_gaussian_splat,
        width: cfg.width,
        height: cfg.height,
    });
    g.add_feature(FroxelVolumetricsFeature {
        enabled: cfg.enable_froxel_volumetrics,
        grid_dims: [160, 90, 64],
    });
    g.add_feature(LookDevPostFxFeature {
        enabled: true,
        width: cfg.width,
        height: cfg.height,
    });
    g
}
