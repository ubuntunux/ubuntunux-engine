//! Public types, shader bundle, and all-enabled defaults for the unified real-time
//! full-graphics pipeline inside `VkRenderer`.

use crate::passes::{
    BloomGodRaysConfig, BokehDofConfig, ColorGradeLutPreset, DebugWireVertex, DeferredDecalGpu,
    FxVertex, GpuParticleState, HudTextLabel, LightDataGpu, MotionBlurConfig, Retro16BitConfig,
    ScreenSpaceGiConfig, StylizedOutlineConfig, TaauRcasConfig, TonemapGradeConfig,
    TonemapOperator,
};
use crate::rhi::ShaderBinaryPair;
use crate::rhi_vk::postfx_pass::PostFxChainConfig;
use ash::vk;

/// Owned collection of every SPIR-V shader binary required by `FullGraphicsRuntime`
/// (`Phase 7-B ~ 9-B`). `Clone`able so window/offscreen resize rebuilds targets cleanly.
#[derive(Clone, Debug)]
pub struct FullGraphicsShaderBlobs {
    pub gbuffer_standard: ShaderBinaryPair,
    pub minz_spv: Vec<u32>,
    pub cull_spv: Vec<u32>,
    pub decal_spv: Vec<u32>,
    pub gtao_spv: Vec<u32>,
    pub ssr_spv: Vec<u32>,
    pub ssgi_spv: Vec<u32>,
    pub blend_cube_spv: Vec<u32>,
    pub convolve_cube_spv: Vec<u32>,
    pub prefilter_cube_spv: Vec<u32>,
    pub deferred_lit_hdr_spv: Vec<u32>,
    pub atmo_transmittance_spv: Vec<u32>,
    pub atmo_irradiance_spv: Vec<u32>,
    pub atmo_scattering_spv: Vec<u32>,
    pub froxel_inject_spv: Vec<u32>,
    pub froxel_integrate_spv: Vec<u32>,
    pub atmo_deferred_composite_spv: Vec<u32>,
    pub particle_sim_spv: Vec<u32>,
    pub fx_translucent: ShaderBinaryPair,
    pub taau_spv: Vec<u32>,
    pub rcas_spv: Vec<u32>,
    pub motion_blur_spv: Vec<u32>,
    pub bokeh_dof_spv: Vec<u32>,
    pub bloom_spv: Vec<u32>,
    pub god_rays_spv: Vec<u32>,
    pub auto_exposure_spv: Vec<u32>,
    pub tonemap_grade_spv: Vec<u32>,
    pub outline_spv: Vec<u32>,
    pub retro_spv: Vec<u32>,
    pub sprite_2d: ShaderBinaryPair,
    pub debug_wire: ShaderBinaryPair,
}

/// Optional per-frame extra inputs for the unified full-graphics pipeline.
#[derive(Clone, Debug)]
pub struct FullGraphicsFrameExtras {
    pub decals: Vec<DeferredDecalGpu>,
    pub lights: Vec<LightDataGpu>,
    pub hud_title: String,
    pub hud_subline: String,
    pub extra_hud_labels: Vec<HudTextLabel>,
    pub custom_ribbon_verts: Vec<FxVertex>,
    pub particle_bursts: Vec<GpuParticleState>,
    pub debug_wires: Vec<DebugWireVertex>,
    pub time_sec: f32,
}

impl Default for FullGraphicsFrameExtras {
    fn default() -> Self {
        Self {
            decals: Vec::new(),
            lights: Vec::new(),
            hud_title: "GoldenHammer · Full Graphics Pipeline".to_owned(),
            hud_subline: "TAAU · IBL · GTAO/SSR/SSGI · Bruneton Sky · Froxel Fog · Bloom · ACES"
                .to_owned(),
            extra_hud_labels: Vec::new(),
            custom_ribbon_verts: Vec::new(),
            particle_bursts: Vec::new(),
            debug_wires: Vec::new(),
            time_sec: 0.0,
        }
    }
}

/// Output target for a `FullGraphicsRuntime` frame submission.
pub(crate) enum FullGfxOutput {
    OffscreenReadback {
        readback_buffer: vk::Buffer,
    },
    SwapchainPresent {
        image: vk::Image,
        format: vk::Format,
    },
}

/// Builds the default high-end Post-FX configuration with all modern features enabled.
/// (`retro_16bit` stays off so native HD clarity is preserved.)
pub(crate) fn default_all_enabled_postfx_config(sun_uv: [f32; 2]) -> PostFxChainConfig {
    PostFxChainConfig {
        taau: TaauRcasConfig {
            enabled: true,
            history_weight: 0.78,
            rcas_sharpness: 0.35,
            reset_history: false,
        },
        rcas_enabled: true,
        motion_blur: MotionBlurConfig {
            enabled: true,
            strength: 0.65,
            max_radius_uv: 0.02,
        },
        dof: BokehDofConfig {
            enabled: true,
            focus_depth_rev_z: 0.0, // center-weighted autofocus keeps combat subject crisp
            coc_scale: 14.0,
            max_radius_px: 4.0,
        },
        bloom_rays: BloomGodRaysConfig {
            bloom_enabled: true,
            bloom_threshold: 1.25,
            bloom_intensity: 0.24,
            god_rays_enabled: true,
            sun_uv,
            god_rays_density: 0.85,
            god_rays_decay: 0.93,
            god_rays_intensity: 0.22,
        },
        tonemap: TonemapGradeConfig {
            operator: TonemapOperator::AcesFilmic,
            use_auto_exposure: true,
            manual_exposure: 0.72,
            lut_preset: ColorGradeLutPreset::WarmCinematic,
            lut_strength: 0.22,
            vignette_strength: 0.28,
        },
        outline: StylizedOutlineConfig {
            enabled: true,
            depth_threshold: 0.055,
            normal_threshold: 0.62,
            ink_strength: 0.12,
        },
        retro: Retro16BitConfig {
            enabled: false,
            pixel_scale: 4.0,
            dither_strength: 0.0,
        },
    }
}

pub(crate) fn default_all_enabled_gi_config() -> ScreenSpaceGiConfig {
    ScreenSpaceGiConfig {
        gtao_radius_m: 1.8,
        gtao_power: 1.35,
        gtao_bias: 0.08,
        ssr_max_distance_m: 24.0,
        ssr_thickness_m: 0.65,
        ssr_roughness_cutoff: 0.68,
        ssr_intensity: 0.85,
        ssgi_radius_m: 3.6,
        ssgi_intensity: 0.72,
        ssgi_thickness_m: 0.8,
    }
}

pub(crate) fn internal_extent_for(disp_w: u32, disp_h: u32) -> (u32, u32) {
    let dw = disp_w.max(64);
    let dh = disp_h.max(64);
    // Keep even dimensions so 1/2, 1/4, 1/8 bloom mips stay cleanly aligned.
    let iw = (((dw as f32) * 0.67).round() as u32).max(64) & !1;
    let ih = (((dh as f32) * 0.67).round() as u32).max(64) & !1;
    (iw.max(64), ih.max(64))
}

pub(crate) fn extract_frustum_planes_lh_rev_z(vp: &nalgebra::Matrix4<f32>) -> [[f32; 4]; 6] {
    let r0 = [vp.m11, vp.m12, vp.m13, vp.m14];
    let r1 = [vp.m21, vp.m22, vp.m23, vp.m24];
    let r2 = [vp.m31, vp.m32, vp.m33, vp.m34];
    let r3 = [vp.m41, vp.m42, vp.m43, vp.m44];
    let norm = |p: [f32; 4]| {
        let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-6);
        [p[0] / len, p[1] / len, p[2] / len, p[3] / len]
    };
    let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    [
        norm(add(r3, r0)),
        norm(sub(r3, r0)),
        norm(add(r3, r1)),
        norm(sub(r3, r1)),
        norm(r2),
        norm(sub(r3, r2)),
    ]
}

pub(crate) fn mat4_to_cols(m: &nalgebra::Matrix4<f32>) -> [[f32; 4]; 4] {
    [
        [m.m11, m.m21, m.m31, m.m41],
        [m.m12, m.m22, m.m32, m.m42],
        [m.m13, m.m23, m.m33, m.m43],
        [m.m14, m.m24, m.m34, m.m44],
    ]
}

pub(crate) fn cols_to_mat4(c: &[[f32; 4]; 4]) -> nalgebra::Matrix4<f32> {
    nalgebra::Matrix4::from_columns(&[
        nalgebra::Vector4::new(c[0][0], c[0][1], c[0][2], c[0][3]),
        nalgebra::Vector4::new(c[1][0], c[1][1], c[1][2], c[1][3]),
        nalgebra::Vector4::new(c[2][0], c[2][1], c[2][2], c[2][3]),
        nalgebra::Vector4::new(c[3][0], c[3][1], c[3][2], c[3][3]),
    ])
}

pub(crate) fn is_srgb_format(fmt: vk::Format) -> bool {
    matches!(fmt, vk::Format::R8G8B8A8_SRGB | vk::Format::B8G8R8A8_SRGB)
}
