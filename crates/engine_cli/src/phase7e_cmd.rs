//! Phase 7-E verification: 10-shader TAAU+RCAS & Post-FX suite, `RenderUpscaler` trait,
//! `0.67x -> 1.0x` TAAU+RCAS vs Native `1.0x`, and individual A/B toggles.

use crate::phase7e_scene::{build_scene_geometry, mean_laplacian_sharpness};
use anyhow::Result;
use engine_pipeline::cook_shd::{
    compile_phase7b_core_binaries, compile_phase7d_core_binaries, compile_phase7e_core_binaries,
    compile_phase7e_shader_suite,
};
use engine_render::{
    BloomGodRaysFeature, BokehDofConfig, ColorGradeLutPreset, MotionBlurConfig, Phase7eShaderBlobs,
    PhysicalBokehDofFeature, PostFxChainConfig, PostFxChainPass, RenderGraph, RenderUpscaler,
    Retro16BitConfig, Retro16BitFeature, ShaderBinaryPair, StylizedOutlineConfig,
    StylizedOutlineFeature, TaauRcasConfig, TaauRcasFeature, TaauRcasUpscaler, TonemapGradeConfig,
    TonemapGradeFeature, TonemapOperator, UpscalerFrameInputs, VelocityMotionBlurFeature,
    compute_rgba8_ssim, encode_rgba8_png, halton_2_3_jitter_ndc,
};
use std::fs;
use std::path::PathBuf;

pub fn run_phase7e_verify(shaders_dir: Option<PathBuf>, out_dir: PathBuf) -> Result<()> {
    fs::create_dir_all(&out_dir)?;
    let shaders_root = shaders_dir.unwrap_or_else(|| {
        for cand in [
            PathBuf::from("ubuntunux_asset_manager/shaders"),
            PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager/shaders"),
        ] {
            if cand.is_dir() {
                return cand;
            }
        }
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders")
    });

    // 1. Compile & reflect all 10 Phase 7-E GLSL compute shaders.
    let suite = compile_phase7e_shader_suite(&shaders_root)?;
    if suite.shaders_compiled != 10
        || !suite.diagnostics.is_empty()
        || suite.max_push_constant_bytes > 128
    {
        anyhow::bail!(
            "Phase 7-E shader suite failed: count={}, max_pc={}, diags={:?}",
            suite.shaders_compiled,
            suite.max_push_constant_bytes,
            suite.diagnostics
        );
    }
    let b7b = compile_phase7b_core_binaries(&shaders_root)?;
    let b7d = compile_phase7d_core_binaries(&shaders_root)?;
    let b7e = compile_phase7e_core_binaries(&shaders_root)?;

    // 2. Verify RenderUpscaler trait + 7-feature RenderGraph compilation.
    let (dw, dh, iw, ih) = (640u32, 360u32, 429u32, 241u32);
    let mut upscaler = TaauRcasUpscaler::default();
    let j0 = upscaler.recommended_jitter(0, iw, ih);
    upscaler.prepare_frame(&UpscalerFrameInputs {
        internal_width: iw,
        internal_height: ih,
        display_width: dw,
        display_height: dh,
        jitter_ndc: j0,
        history_weight: 0.78,
        rcas_sharpness: 0.65,
        reset_history: true,
    });
    let mut rg = RenderGraph::new();
    let (mb_on, dof_on) = (
        MotionBlurConfig {
            enabled: true,
            ..Default::default()
        },
        BokehDofConfig {
            enabled: true,
            ..Default::default()
        },
    );
    let br_on = engine_render::BloomGodRaysConfig {
        bloom_enabled: true,
        god_rays_enabled: true,
        ..Default::default()
    };
    let (out_on, ret_on) = (
        StylizedOutlineConfig {
            enabled: true,
            ..Default::default()
        },
        Retro16BitConfig {
            enabled: true,
            ..Default::default()
        },
    );
    rg.add_feature(TaauRcasFeature::default());
    rg.add_feature(VelocityMotionBlurFeature {
        width: dw,
        height: dh,
        config: mb_on,
    });
    rg.add_feature(PhysicalBokehDofFeature {
        width: dw,
        height: dh,
        config: dof_on,
    });
    rg.add_feature(BloomGodRaysFeature {
        width: dw,
        height: dh,
        config: br_on,
    });
    rg.add_feature(TonemapGradeFeature::default());
    rg.add_feature(StylizedOutlineFeature {
        width: dw,
        height: dh,
        config: out_on,
    });
    rg.add_feature(Retro16BitFeature {
        width: dw,
        height: dh,
        config: ret_on,
    });
    let compiled_rg = rg.compile();
    if compiled_rg.report.execution_order.len() != 7 {
        anyhow::bail!(
            "expected 7 active Phase 7-E passes, got {:?}",
            compiled_rg.report.execution_order
        );
    }

    let gb_std = ShaderBinaryPair {
        vertex_spirv: b7b.standard_vs.spirv_words,
        vertex_entry: b7b.standard_vs.entry_point,
        fragment_spirv: b7b.standard_fs.spirv_words,
        fragment_entry: b7b.standard_fs.entry_point,
    };
    let blobs = Phase7eShaderBlobs {
        gbuffer_standard: &gb_std,
        atmo_transmittance_spv: &b7d.atmo_transmittance_cs.spirv_words,
        atmo_irradiance_spv: &b7d.atmo_irradiance_cs.spirv_words,
        atmo_scattering_spv: &b7d.atmo_scattering_cs.spirv_words,
        atmo_sky_composite_spv: &b7d.atmo_sky_composite_cs.spirv_words,
        taau_spv: &b7e.taau_resolve_cs.spirv_words,
        rcas_spv: &b7e.rcas_hdr_cs.spirv_words,
        motion_blur_spv: &b7e.motion_blur_cs.spirv_words,
        bokeh_dof_spv: &b7e.bokeh_dof_cs.spirv_words,
        bloom_spv: &b7e.bloom_dual_filter_cs.spirv_words,
        god_rays_spv: &b7e.god_rays_cs.spirv_words,
        auto_exposure_spv: &b7e.auto_exposure_cs.spirv_words,
        tonemap_grade_spv: &b7e.tonemap_grade_cs.spirv_words,
        outline_spv: &b7e.stylized_outline_cs.spirv_words,
        retro_spv: &b7e.retro_16bit_cs.spirv_words,
    };

    // 3. Render Native 1.0x clean baseline (640x360)
    let base_cfg = PostFxChainConfig {
        taau: TaauRcasConfig {
            enabled: false,
            history_weight: 0.78,
            rcas_sharpness: 0.72,
            reset_history: true,
        },
        rcas_enabled: false,
        tonemap: TonemapGradeConfig {
            operator: TonemapOperator::AgxPunchy,
            manual_exposure: 1.05,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut native_pass = PostFxChainPass::new_headless(dw, dh, dw, dh, 16, &blobs)?;
    let (n_inst, n_mat, n_draws, n_frame, n_inv_vp) = build_scene_geometry(&mut native_pass)?;
    let (native_rep, native_rgba) = native_pass.execute_frame(
        &n_frame,
        &n_inst,
        &n_mat,
        &n_draws,
        n_inv_vp,
        [0.0, 0.0],
        true,
        &base_cfg,
    )?;
    let (_, mb_rgba) = native_pass.execute_frame(
        &n_frame,
        &n_inst,
        &n_mat,
        &n_draws,
        n_inv_vp,
        [0.0, 0.0],
        true,
        &PostFxChainConfig {
            motion_blur: MotionBlurConfig {
                enabled: true,
                strength: 2.2,
                max_radius_uv: 0.06,
            },
            ..base_cfg.clone()
        },
    )?;
    let (_, dof_rgba) = native_pass.execute_frame(
        &n_frame,
        &n_inst,
        &n_mat,
        &n_draws,
        n_inv_vp,
        [0.0, 0.0],
        true,
        &PostFxChainConfig {
            dof: BokehDofConfig {
                enabled: true,
                focus_depth_rev_z: 0.035,
                coc_scale: 38.0,
                max_radius_px: 10.0,
            },
            ..base_cfg.clone()
        },
    )?;
    let (_, bloom_rgba) = native_pass.execute_frame(
        &n_frame,
        &n_inst,
        &n_mat,
        &n_draws,
        n_inv_vp,
        [0.0, 0.0],
        true,
        &PostFxChainConfig {
            bloom_rays: engine_render::BloomGodRaysConfig {
                bloom_enabled: true,
                bloom_threshold: 0.45,
                bloom_intensity: 1.35,
                god_rays_enabled: true,
                sun_uv: [0.68, 0.25],
                god_rays_density: 0.9,
                god_rays_decay: 0.94,
                god_rays_intensity: 1.1,
            },
            ..base_cfg.clone()
        },
    )?;
    let (_, aces_rgba) = native_pass.execute_frame(
        &n_frame,
        &n_inst,
        &n_mat,
        &n_draws,
        n_inv_vp,
        [0.0, 0.0],
        true,
        &PostFxChainConfig {
            tonemap: TonemapGradeConfig {
                operator: TonemapOperator::AcesFilmic,
                manual_exposure: 1.05,
                ..Default::default()
            },
            ..base_cfg.clone()
        },
    )?;
    let (_, lut_rgba) = native_pass.execute_frame(
        &n_frame,
        &n_inst,
        &n_mat,
        &n_draws,
        n_inv_vp,
        [0.0, 0.0],
        true,
        &PostFxChainConfig {
            tonemap: TonemapGradeConfig {
                operator: TonemapOperator::AgxPunchy,
                lut_preset: ColorGradeLutPreset::WarmCinematic,
                lut_strength: 0.95,
                manual_exposure: 1.05,
                ..Default::default()
            },
            ..base_cfg.clone()
        },
    )?;
    let (_, out_rgba) = native_pass.execute_frame(
        &n_frame,
        &n_inst,
        &n_mat,
        &n_draws,
        n_inv_vp,
        [0.0, 0.0],
        true,
        &PostFxChainConfig {
            outline: StylizedOutlineConfig {
                enabled: true,
                depth_threshold: 0.008,
                normal_threshold: 0.35,
                ink_strength: 0.95,
            },
            ..base_cfg.clone()
        },
    )?;
    let (retro_rep, retro_rgba) = native_pass.execute_frame(
        &n_frame,
        &n_inst,
        &n_mat,
        &n_draws,
        n_inv_vp,
        [0.0, 0.0],
        true,
        &PostFxChainConfig {
            retro: Retro16BitConfig {
                enabled: true,
                pixel_scale: 4.0,
                dither_strength: 1.1,
            },
            ..base_cfg.clone()
        },
    )?;
    native_pass.shutdown();

    // 4. Render 0.67x internal -> 1.0x display TAAU + RCAS (4 Halton frames).
    let mut taau_pass = PostFxChainPass::new_headless(dw, dh, iw, ih, 16, &blobs)?;
    let (t_inst, t_mat, t_draws, t_frame, t_inv_vp) = build_scene_geometry(&mut taau_pass)?;
    let taau_no_rcas = PostFxChainConfig {
        taau: TaauRcasConfig {
            enabled: true,
            history_weight: 0.78,
            rcas_sharpness: 0.75,
            reset_history: false,
        },
        rcas_enabled: false,
        tonemap: TonemapGradeConfig {
            operator: TonemapOperator::AgxPunchy,
            manual_exposure: 1.05,
            ..Default::default()
        },
        ..Default::default()
    };
    let taau_with_rcas = PostFxChainConfig {
        rcas_enabled: true,
        ..taau_no_rcas.clone()
    };
    let mut unsharp_rgba = Vec::new();
    for fi in 0..4u32 {
        let j = halton_2_3_jitter_ndc(fi, iw, ih);
        let (_, img) = taau_pass.execute_frame(
            &t_frame,
            &t_inst,
            &t_mat,
            &t_draws,
            t_inv_vp,
            j,
            fi == 0,
            &taau_no_rcas,
        )?;
        unsharp_rgba = img;
    }
    let (taau_rep, rcas_rgba) = taau_pass.execute_frame(
        &t_frame,
        &t_inst,
        &t_mat,
        &t_draws,
        t_inv_vp,
        halton_2_3_jitter_ndc(3, iw, ih),
        true,
        &taau_with_rcas,
    )?;
    let (_, rcas_rep_img) = taau_pass.execute_frame(
        &t_frame,
        &t_inst,
        &t_mat,
        &t_draws,
        t_inv_vp,
        halton_2_3_jitter_ndc(3, iw, ih),
        true,
        &taau_with_rcas,
    )?;

    // Save PNGs
    for (name, buf) in [
        ("native_100x.png", &native_rgba),
        ("taau_067x_rcas.png", &rcas_rgba),
        ("ab_motion_blur.png", &mb_rgba),
        ("ab_bokeh_dof.png", &dof_rgba),
        ("ab_bloom_godrays.png", &bloom_rgba),
        ("ab_aces.png", &aces_rgba),
        ("ab_lut_warm.png", &lut_rgba),
        ("ab_outline.png", &out_rgba),
        ("ab_retro_16bit.png", &retro_rgba),
    ] {
        fs::write(out_dir.join(name), encode_rgba8_png(buf, dw, dh)?)?;
    }

    let repeat_ssim = compute_rgba8_ssim(&rcas_rgba, &rcas_rep_img, dw, dh)?.ssim;
    let taau_vs_native_ssim = compute_rgba8_ssim(&native_rgba, &rcas_rgba, dw, dh)?.ssim;
    let sharp_unsharp = mean_laplacian_sharpness(&unsharp_rgba, dw, dh);
    let sharp_rcas = mean_laplacian_sharpness(&rcas_rgba, dw, dh);
    let rcas_sharpness_ratio = sharp_rcas / sharp_unsharp.max(1e-6);

    let d_mb = compute_rgba8_ssim(&native_rgba, &mb_rgba, dw, dh)?.ssim;
    let d_dof = compute_rgba8_ssim(&native_rgba, &dof_rgba, dw, dh)?.ssim;
    let d_bloom = compute_rgba8_ssim(&native_rgba, &bloom_rgba, dw, dh)?.ssim;
    let d_aces = compute_rgba8_ssim(&native_rgba, &aces_rgba, dw, dh)?.ssim;
    let d_lut = compute_rgba8_ssim(&native_rgba, &lut_rgba, dw, dh)?.ssim;
    let d_out = compute_rgba8_ssim(&native_rgba, &out_rgba, dw, dh)?.ssim;
    let d_retro = compute_rgba8_ssim(&native_rgba, &retro_rgba, dw, dh)?.ssim;

    let vvl_e = native_rep.vvl_errors + taau_rep.vvl_errors + retro_rep.vvl_errors;
    let vvl_w = native_rep.vvl_warnings + taau_rep.vvl_warnings + retro_rep.vvl_warnings;

    let payload = serde_json::json!({
        "phase": "7-E",
        "shader_suite": {
            "shaders_compiled": suite.shaders_compiled,
            "glsl_modules": suite.glsl_modules.len(),
            "max_push_constant_bytes": suite.max_push_constant_bytes,
        },
        "render_graph_passes": compiled_rg.report.execution_order,
        "upscaler_backend": upscaler.name(),
        "taau_067x_report": taau_rep,
        "native_100x_report": native_rep,
        "repeat_golden_ssim": repeat_ssim,
        "taau_vs_native_ssim": taau_vs_native_ssim,
        "rcas_sharpness_ratio": rcas_sharpness_ratio,
        "toggle_deltas_ssim": {
            "motion_blur": d_mb,
            "bokeh_dof": d_dof,
            "bloom_godrays": d_bloom,
            "agx_vs_aces": d_aces,
            "lut_warm": d_lut,
            "outline": d_out,
            "retro_16bit": d_retro,
        },
        "vvl_errors": vvl_e,
        "vvl_warnings": vvl_w,
    });
    let json = serde_json::to_string_pretty(&payload)?;
    fs::write(out_dir.join("phase7e_report.json"), &json)?;
    println!("{json}");

    if repeat_ssim < 0.9999 {
        anyhow::bail!("repeat determinism failed: {repeat_ssim:.6}");
    }
    if taau_vs_native_ssim < 0.88 {
        anyhow::bail!("taau_vs_native_ssim too low: {taau_vs_native_ssim:.6}");
    }
    if rcas_sharpness_ratio <= 1.0 {
        anyhow::bail!("RCAS did not sharpen: ratio={rcas_sharpness_ratio:.4}");
    }
    if d_mb >= 0.995
        || d_dof >= 0.99
        || d_bloom >= 0.99
        || d_aces >= 0.99
        || d_lut >= 0.99
        || d_out >= 0.99
        || d_retro >= 0.98
    {
        anyhow::bail!(
            "one or more Post-FX toggle deltas too small: mb={d_mb:.4} dof={d_dof:.4} bloom={d_bloom:.4} aces={d_aces:.4} lut={d_lut:.4} out={d_out:.4} retro={d_retro:.4}"
        );
    }
    if vvl_e > 0 || vvl_w > 0 {
        anyhow::bail!("VVL issues: errors={vvl_e}, warnings={vvl_w}");
    }
    Ok(())
}
