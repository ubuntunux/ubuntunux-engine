//! Modular Phase 3 `RenderFeature` pass library & standard `RenderGraph` builder.

pub mod env_fx;
pub mod lighting;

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
