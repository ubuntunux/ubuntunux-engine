//! Public types, shader bundle, and Ultra/config-driven helpers for `FullGraphicsRuntime`.

use crate::passes::{
    BloomGodRaysConfig, BokehDofConfig, DebugWireVertex, DeferredDecalGpu, FxVertex,
    GpuParticleState, HudTextLabel, LightDataGpu, MotionBlurConfig, Retro16BitConfig,
    ScreenSpaceGiConfig, StylizedOutlineConfig, TaauRcasConfig, TonemapGradeConfig,
};
use crate::rhi::ShaderBinaryPair;
use crate::rhi_vk::full_gfx_config::FullGraphicsRuntimeConfig;
use crate::rhi_vk::postfx_pass::PostFxChainConfig;
use ash::vk;

/// Owned collection of every SPIR-V shader binary required by `FullGraphicsRuntime`
/// (`StoneAge Ultra` parity: 6 G-Buffer archetypes, shadows, Hi-Z, clustered, IBL, IFFT ocean,
/// multi-scatter atmo, clouds, froxel, temporal SSR/SSGI, PostFX, overlay, AOV).
#[derive(Clone, Debug)]
pub struct FullGraphicsShaderBlobs {
    pub gbuffer_standard: ShaderBinaryPair,
    pub gbuffer_skinned: ShaderBinaryPair,
    pub gbuffer_face: ShaderBinaryPair,
    pub gbuffer_foliage: ShaderBinaryPair,
    pub gbuffer_landscape: ShaderBinaryPair,
    pub gbuffer_triplanar: ShaderBinaryPair,
    pub water_surface: ShaderBinaryPair,
    pub shadow_depth: ShaderBinaryPair,
    pub shadow_depth_skinned: ShaderBinaryPair,
    pub minz_spv: Vec<u32>,
    pub cull_spv: Vec<u32>,
    pub decal_spv: Vec<u32>,
    pub gtao_spv: Vec<u32>,
    pub ssr_spv: Vec<u32>,
    pub ssgi_spv: Vec<u32>,
    pub blend_cube_spv: Vec<u32>,
    pub convolve_cube_spv: Vec<u32>,
    pub prefilter_cube_spv: Vec<u32>,
    pub brdf_lut_spv: Vec<u32>,
    pub sky_cubemap_gen_spv: Vec<u32>,
    pub cluster_cull_spv: Vec<u32>,
    pub deferred_lit_hdr_spv: Vec<u32>,
    pub fft_ocean_h0_spv: Vec<u32>,
    pub fft_ocean_time_spv: Vec<u32>,
    pub fft_ocean_ifft_spv: Vec<u32>,
    pub fft_ocean_assemble_spv: Vec<u32>,
    pub atmo_transmittance_spv: Vec<u32>,
    pub atmo_irradiance_spv: Vec<u32>,
    pub atmo_scattering_spv: Vec<u32>,
    pub atmo_multiscatter_spv: Vec<u32>,
    pub cloud_noise_bake_spv: Vec<u32>,
    pub froxel_inject_spv: Vec<u32>,
    pub froxel_integrate_spv: Vec<u32>,
    pub atmo_sky_composite_spv: Vec<u32>,
    pub atmo_deferred_composite_spv: Vec<u32>,
    pub scene_color_mips_spv: Vec<u32>,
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
    pub ultra_aov_view_spv: Vec<u32>,
    pub sprite_2d: ShaderBinaryPair,
    pub debug_wire: ShaderBinaryPair,
    pub ui_component: ShaderBinaryPair,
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
    pub styled_ui_quads: Vec<crate::rhi_vk::StyledUiQuadGpu>,
    pub time_sec: f32,
}

impl Default for FullGraphicsFrameExtras {
    fn default() -> Self {
        Self {
            decals: Vec::new(),
            lights: Vec::new(),
            hud_title: "GoldenHammer · Ultra Full Graphics".to_owned(),
            hud_subline:
                "1.0x Native · 6-Archetype · CSM PCSS · DPSM · 2D IFFT Ocean · Clouds · Froxel"
                    .to_owned(),
            extra_hud_labels: Vec::new(),
            custom_ribbon_verts: Vec::new(),
            particle_bursts: Vec::new(),
            debug_wires: Vec::new(),
            styled_ui_quads: Vec::new(),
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

pub(crate) fn postfx_config_from_runtime(
    cfg: &FullGraphicsRuntimeConfig,
    sun_uv: [f32; 2],
) -> PostFxChainConfig {
    PostFxChainConfig {
        taau: TaauRcasConfig {
            enabled: true,
            history_weight: if cfg.render_scale >= 0.99 { 0.82 } else { 0.78 },
            rcas_sharpness: if cfg.render_scale >= 0.99 {
                crate::rhi_vk::stoneage_ultra_constants::RCAS_SHARPNESS_NATIVE
            } else {
                crate::rhi_vk::stoneage_ultra_constants::RCAS_SHARPNESS_UPSCALED
            },
            reset_history: false,
        },
        rcas_enabled: true,
        motion_blur: MotionBlurConfig {
            enabled: cfg.enable_motion_blur,
            strength: 0.55,
            max_radius_uv: 0.018,
        },
        dof: BokehDofConfig {
            enabled: cfg.enable_dof,
            focus_depth_rev_z: cfg.focus_depth_rev_z,
            coc_scale: 1.2,
            max_radius_px: 2.5,
        },
        bloom_rays: BloomGodRaysConfig {
            bloom_enabled: cfg.enable_bloom,
            bloom_threshold: 1.25,
            bloom_intensity: crate::rhi_vk::stoneage_ultra_constants::BLOOM_INTENSITY_ULTRA,
            god_rays_enabled: cfg.enable_god_rays,
            sun_uv,
            god_rays_density: crate::rhi_vk::stoneage_ultra_constants::GOD_RAYS_DENSITY_ULTRA,
            god_rays_decay: crate::rhi_vk::stoneage_ultra_constants::GOD_RAYS_DECAY_ULTRA,
            god_rays_intensity: 0.20,
        },
        tonemap: TonemapGradeConfig {
            operator: cfg.tonemap,
            use_auto_exposure: cfg.enable_auto_exposure,
            manual_exposure: cfg.manual_exposure,
            lut_preset: cfg.lut_preset,
            lut_strength: cfg.lut_strength,
            vignette_strength: crate::rhi_vk::stoneage_ultra_constants::VIGNETTE_STRENGTH_ULTRA,
        },
        outline: StylizedOutlineConfig {
            enabled: cfg.enable_outline,
            depth_threshold: 0.055,
            normal_threshold: 0.62,
            ink_strength: 0.10,
        },
        retro: Retro16BitConfig {
            enabled: cfg.enable_retro_16bit,
            pixel_scale: 4.0,
            dither_strength: if cfg.enable_retro_16bit { 0.35 } else { 0.0 },
        },
    }
}

pub(crate) fn gi_config_from_runtime(cfg: &FullGraphicsRuntimeConfig) -> ScreenSpaceGiConfig {
    ScreenSpaceGiConfig {
        gtao_radius_m: crate::rhi_vk::stoneage_ultra_constants::GTAO_RADIUS_ULTRA,
        gtao_power: 1.35,
        gtao_bias: 0.08,
        ssr_max_distance_m: 26.0,
        ssr_thickness_m: 0.7,
        ssr_roughness_cutoff: 0.72,
        ssr_intensity: if cfg.enable_ssr { 0.88 } else { 0.0 },
        ssgi_radius_m: 4.0,
        ssgi_intensity: if cfg.enable_ssgi { 0.78 } else { 0.0 },
        ssgi_thickness_m: 0.85,
    }
}

pub(crate) fn internal_extent_for_scale(disp_w: u32, disp_h: u32, scale: f32) -> (u32, u32) {
    let dw = disp_w.max(64);
    let dh = disp_h.max(64);
    let s = scale.clamp(0.5, 1.0);
    if s >= 0.995 {
        return (dw, dh);
    }
    let iw = (((dw as f32) * s).round() as u32).max(64) & !1;
    let ih = (((dh as f32) * s).round() as u32).max(64) & !1;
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
