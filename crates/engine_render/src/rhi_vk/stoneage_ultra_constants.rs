//! Exact `StoneAge` (`RustEngine3D`) highest-spec (`Ultra`) graphics constants and
//! Forest clear-daytime environment baseline.

/// Default Forest clear daytime hour matching StoneAge parity baseline.
pub const DEFAULT_TIME_OF_DAY_HOURS: f32 = 10.5;
pub const SUN_LIGHT_COLOR: [f32; 3] = [1.25, 1.18, 1.06];
pub const MOON_LIGHT_COLOR: [f32; 3] = [0.085, 0.105, 0.165];
pub const FOREST_CLOUD_COVERAGE: f32 = 0.58;
pub const FOREST_FOG_DENSITY: f32 = 0.0020;
pub const FOREST_FOG_TINT: [f32; 3] = [0.42, 0.62, 0.88];
pub const FOREST_FOG_START_M: f32 = 35.0;
pub const FOREST_GROUND_BOUNCE: [f32; 3] = [0.46, 0.42, 0.28];
pub const FOREST_WIND_DIR: [f32; 2] = [1.0, 0.0];
pub const FOREST_WIND_STRENGTH: f32 = 0.30;

/// 4-cascade CSM and 4-light 512px DPSM shadow constants.
pub const CSM_SPLITS_ULTRA: [f32; 4] = [18.0, 52.0, 140.0, 340.0];
pub const CSM_SHADOW_DEPTH_M: f32 = 1000.0;
pub const CSM_EYE_OFFSET_M: f32 = 450.0;
pub const CSM_SLOPE_BIAS: f32 = 2.5;
pub const CSM_CONSTANT_BIAS: f32 = 1.25;
pub const DPSM_TILE_ULTRA: u32 = 512;
pub const DPSM_LIGHT_COUNT_ULTRA: usize = 4;

/// PostFX, exposure, GI, and froxel fog constants.
pub const BLOOM_INTENSITY_ULTRA: f32 = 0.11;
pub const GOD_RAYS_DENSITY_ULTRA: f32 = 0.92;
pub const GOD_RAYS_DECAY_ULTRA: f32 = 0.945;
pub const VIGNETTE_STRENGTH_ULTRA: f32 = 0.15;
pub const MANUAL_EXPOSURE_ULTRA: f32 = 0.90;
pub const AUTO_EXPOSURE_TARGET_KEY_DAY: f32 = 0.32;
pub const AUTO_EXPOSURE_TARGET_KEY_NIGHT: f32 = 0.24;
pub const RCAS_SHARPNESS_NATIVE: f32 = 0.25;
pub const RCAS_SHARPNESS_UPSCALED: f32 = 0.45;
pub const GTAO_RADIUS_ULTRA: f32 = 2.0;
pub const FROXEL_NEAR_M: f32 = 0.5;
pub const FROXEL_FAR_M: f32 = 160.0;

/// 4-cascade FFT ocean reference constants.
pub const OCEAN_CASCADE_GRID_SIZES: [f32; 4] = [5488.0, 392.0, 28.0, 2.0];
pub const OCEAN_CASCADE_CHOPPINESS: [f32; 4] = [2.3, 2.1, 1.3, 0.9];
pub const OCEAN_WIND_SPEED: f32 = 5.0;
pub const OCEAN_OMEGA: f32 = 0.84;
pub const OCEAN_AMPLITUDE: f32 = 0.5;
