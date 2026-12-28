//! Phase 7-D verification: 11-shader Atmosphere/Fog/Ocean/Water/FX suite,
//! Bruneton 3-LUT sky (Day / Twilight / Night), 3D Froxel Volumetric Fog,
//! Shared-Memory FFT Ocean spectrum/foam, unified `water_surface.slang` (lake + waterfall),
//! and `forward_stylized_fx.slang` (flame/aura shield).

use anyhow::Result;
use core_math::{Mat4, Transform, Vec3};
use engine_pipeline::cook_shd::{
    compile_phase7b_core_binaries, compile_phase7d_core_binaries, compile_phase7d_shader_suite,
};
use engine_render::{
    AtmosphereParams, BrunetonAtmosphereFeature, EnvironmentScenePass, ForwardStylizedFxFeature,
    FroxelFogConfig, FroxelVolumetricFogFeature, GlobalFrameUniform, InstanceDataGpu,
    MaterialDataGpu, OceanWaterConfig, OceanWaterFeature, Phase7dShaderBlobs, RenderGraph,
    SHADING_DEFAULT_LIT, ShaderBinaryPair, TranslucentDrawRef, build_procedural_box_mesh,
    build_procedural_cylinder_mesh, compute_rgba8_ssim, encode_rgba8_png,
};
use std::fs;
use std::path::PathBuf;

fn mat4_to_cols(m: &Mat4) -> [[f32; 4]; 4] {
    [
        [m.m11, m.m21, m.m31, m.m41],
        [m.m12, m.m22, m.m32, m.m42],
        [m.m13, m.m23, m.m33, m.m43],
        [m.m14, m.m24, m.m34, m.m44],
    ]
}

pub fn run_phase7d_verify(shaders_dir: Option<PathBuf>, out_dir: PathBuf) -> Result<()> {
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

    // 1. Compile & reflect all 11 Phase 7-D shaders.
    let suite = compile_phase7d_shader_suite(&shaders_root)?;
    if suite.shaders_compiled != 11
        || !suite.diagnostics.is_empty()
        || suite.max_push_constant_bytes > 128
    {
        anyhow::bail!(
            "Phase 7-D shader suite failed: count={}, max_pc={}, diags={:?}",
            suite.shaders_compiled,
            suite.max_push_constant_bytes,
            suite.diagnostics
        );
    }
    let b7b = compile_phase7b_core_binaries(&shaders_root)?;
    let b7d = compile_phase7d_core_binaries(&shaders_root)?;

    // 2. Verify all 4 Phase 7-D RenderFeatures compile cleanly in RenderGraph.
    let (width, height) = (640u32, 360u32);
    let mut rg = RenderGraph::new();
    rg.add_feature(BrunetonAtmosphereFeature::default());
    rg.add_feature(FroxelVolumetricFogFeature::default());
    rg.add_feature(OceanWaterFeature::default());
    rg.add_feature(ForwardStylizedFxFeature::default());
    let compiled_rg = rg.compile();
    if compiled_rg.report.execution_order.len() != 4 {
        anyhow::bail!(
            "expected 4 active Phase 7-D RenderGraph passes, got {:?}",
            compiled_rg.report.execution_order
        );
    }

    // 3. Spin up EnvironmentScenePass (640x360).
    let gb_std = ShaderBinaryPair {
        vertex_spirv: b7b.standard_vs.spirv_words,
        vertex_entry: b7b.standard_vs.entry_point,
        fragment_spirv: b7b.standard_fs.spirv_words,
        fragment_entry: b7b.standard_fs.entry_point,
    };
    let water_sh = ShaderBinaryPair {
        vertex_spirv: b7d.water_vs.spirv_words,
        vertex_entry: b7d.water_vs.entry_point,
        fragment_spirv: b7d.water_fs.spirv_words,
        fragment_entry: b7d.water_fs.entry_point,
    };
    let fx_sh = ShaderBinaryPair {
        vertex_spirv: b7d.fx_vs.spirv_words,
        vertex_entry: b7d.fx_vs.entry_point,
        fragment_spirv: b7d.fx_fs.spirv_words,
        fragment_entry: b7d.fx_fs.entry_point,
    };
    let blobs = Phase7dShaderBlobs {
        gbuffer_standard: &gb_std,
        atmo_transmittance_spv: &b7d.atmo_transmittance_cs.spirv_words,
        atmo_irradiance_spv: &b7d.atmo_irradiance_cs.spirv_words,
        atmo_scattering_spv: &b7d.atmo_scattering_cs.spirv_words,
        atmo_sky_composite_spv: &b7d.atmo_sky_composite_cs.spirv_words,
        froxel_inject_spv: &b7d.froxel_inject_cs.spirv_words,
        froxel_integrate_spv: &b7d.froxel_integrate_cs.spirv_words,
        fft_ocean_spectrum_spv: &b7d.fft_ocean_spectrum_cs.spirv_words,
        water_shaders: &water_sh,
        fx_shaders: &fx_sh,
    };
    let mut pass = EnvironmentScenePass::new_headless(width, height, 32, &blobs)?;

    // Build crater lake basin + cliff waterfall + coastal pillars + water plane + waterfall chute + aura shield.
    let mesh_basin = pass.append_mesh(&build_procedural_box_mesh([18.0, 0.4, 18.0], 0.0))?;
    let mesh_cliff = pass.append_mesh(&build_procedural_box_mesh([9.0, 4.2, 3.0], 0.0))?;
    let mesh_pillar = pass.append_mesh(&build_procedural_cylinder_mesh(0.95, 4.5, 2.25, 16))?;
    let mesh_water = pass.append_mesh(&build_procedural_box_mesh([17.5, 0.05, 17.5], 0.0))?;
    let mesh_waterfall = pass.append_mesh(&build_procedural_box_mesh([2.4, 4.1, 0.14], 0.0))?;
    let mesh_aura = pass.append_mesh(&build_procedural_cylinder_mesh(1.45, 3.2, 1.6, 20))?;

    let materials = vec![
        // 0: Crater stone floor
        MaterialDataGpu {
            base_color_factor: [0.36, 0.34, 0.30, 1.0],
            pbr_shading: [0.85, 0.05, 1.0, SHADING_DEFAULT_LIT],
            ..Default::default()
        },
        // 1: Dark volcanic cliff
        MaterialDataGpu {
            base_color_factor: [0.28, 0.25, 0.23, 1.0],
            pbr_shading: [0.88, 0.05, 1.0, SHADING_DEFAULT_LIT],
            ..Default::default()
        },
        // 2: Lake water (`water_surface.slang`, waterfall_flag=0)
        MaterialDataGpu {
            base_color_factor: [0.20, 0.72, 0.85, 1.0],
            surface_params_0: [0.35, 0.0, 0.65, 1.2],
            ..Default::default()
        },
        // 3: Waterfall chute (`water_surface.slang`, waterfall_flag=1)
        MaterialDataGpu {
            base_color_factor: [0.65, 0.88, 0.98, 1.0],
            surface_params_0: [1.1, 1.0, 0.35, 1.5],
            ..Default::default()
        },
        // 4: Stylized flame/aura energy shield (`forward_stylized_fx.slang`)
        MaterialDataGpu {
            base_color_factor: [1.0, 0.38, 0.08, 1.0],
            emissive_factor_intensity: [1.0, 0.72, 0.22, 1.8],
            surface_params_0: [0.09, 5.5, 1.4, 0.0],
            ..Default::default()
        },
    ];

    let cam_pos = Vec3::new(0.0, 5.8, -18.5);
    let view = core_math::look_at_lh(
        &Vec3::zeros(),
        &(Vec3::new(0.0, 2.8, 10.0) - cam_pos),
        &Vec3::y(),
    );
    let proj =
        core_math::perspective_lh_reverse_z_vk(width as f32 / height as f32, 54.0, 0.2, 160.0);
    let vp = proj * view;
    let inv_vp = vp.try_inverse().expect("VP must be invertible");
    let inv_vp_cols = mat4_to_cols(&inv_vp);

    let mut instances = Vec::new();
    let mut opaque_draws = Vec::new();
    let mut water_draws = Vec::new();
    let mut fx_draws = Vec::new();

    let mut add = |pos: Vec3,
                   yaw: f32,
                   slice: engine_render::MeshArenaSlice,
                   mat_idx: u32,
                   bucket: &mut Vec<TranslucentDrawRef>| {
        let tf = Transform::from_position_euler_yzx(pos - cam_pos, 0.0, yaw, 0.0);
        let idx = instances.len() as u32;
        instances.push(InstanceDataGpu {
            camera_relative_model: tf.to_cols_array_2d(),
            prev_camera_relative_model: tf.to_cols_array_2d(),
            bounds_center_radius: [
                pos.x - cam_pos.x,
                pos.y - cam_pos.y,
                pos.z - cam_pos.z,
                10.0,
            ],
            mesh_material_skin: [mat_idx, 0, 0, 1.0_f32.to_bits()],
            draw_cmd_template: [
                slice.index_count,
                slice.first_index,
                slice.vertex_offset as u32,
                idx,
            ],
        });
        bucket.push(TranslucentDrawRef {
            slice,
            instance_index: idx,
        });
    };

    // Opaque basin + cliff + distant coastal pillars
    add(
        Vec3::new(0.0, -1.3, 6.0),
        0.0,
        mesh_basin,
        0,
        &mut opaque_draws,
    );
    add(
        Vec3::new(0.0, 3.8, 17.5),
        0.0,
        mesh_cliff,
        1,
        &mut opaque_draws,
    );
    add(
        Vec3::new(-9.5, 0.0, 8.0),
        0.2,
        mesh_pillar,
        1,
        &mut opaque_draws,
    );
    add(
        Vec3::new(9.5, 0.0, 8.0),
        -0.2,
        mesh_pillar,
        1,
        &mut opaque_draws,
    );
    add(
        Vec3::new(-12.5, 0.0, 19.0),
        0.0,
        mesh_pillar,
        0,
        &mut opaque_draws,
    );
    add(
        Vec3::new(12.5, 0.0, 19.0),
        0.0,
        mesh_pillar,
        0,
        &mut opaque_draws,
    );

    // Unified water: lake plane + waterfall chute
    add(
        Vec3::new(0.0, 0.2, 5.5),
        0.0,
        mesh_water,
        2,
        &mut water_draws,
    );
    add(
        Vec3::new(0.0, 4.1, 14.3),
        0.0,
        mesh_waterfall,
        3,
        &mut water_draws,
    );

    // Procedural flame/aura energy shield hovering on the left island pier
    add(Vec3::new(-4.8, 0.25, 3.5), 0.0, mesh_aura, 4, &mut fx_draws);

    let make_frame = |sun_d: [f32; 3], sun_i: f32, t: f32| GlobalFrameUniform {
        view_proj_cam_rel: mat4_to_cols(&vp),
        prev_view_proj_cam_rel: mat4_to_cols(&vp),
        view_cam_rel: mat4_to_cols(&view),
        sun_dir_intensity: [sun_d[0], sun_d[1], sun_d[2], sun_i],
        camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, t],
        jitter_curr_prev: [0.0; 4],
        wind_dir_strength: [0.8, 1.2, 0.6, 0.3],
        screen_size_inv: [
            width as f32,
            height as f32,
            1.0 / width as f32,
            1.0 / height as f32,
        ],
    };

    let fog_on = FroxelFogConfig::default();
    let fog_off = FroxelFogConfig {
        enabled: false,
        ..FroxelFogConfig::default()
    };
    let ocean = OceanWaterConfig::default();
    let day = AtmosphereParams::day();
    let twilight = AtmosphereParams::twilight();
    let night = AtmosphereParams::night();

    let (day_rep, day_rgba, extras) = pass.execute_environment_scene(
        &make_frame(day.sun_dir, day.sun_intensity, 2.4),
        &instances,
        &materials,
        &opaque_draws,
        &water_draws,
        &fx_draws,
        inv_vp_cols,
        &day,
        &fog_on,
        &ocean,
        2.4,
        true,
    )?;
    let (_, day_repeat_rgba, _) = pass.execute_environment_scene(
        &make_frame(day.sun_dir, day.sun_intensity, 2.4),
        &instances,
        &materials,
        &opaque_draws,
        &water_draws,
        &fx_draws,
        inv_vp_cols,
        &day,
        &fog_on,
        &ocean,
        2.4,
        false,
    )?;
    let (_, night_nofog_rgba, _) = pass.execute_environment_scene(
        &make_frame(night.sun_dir, night.sun_intensity, 2.4),
        &instances,
        &materials,
        &opaque_draws,
        &water_draws,
        &fx_draws,
        inv_vp_cols,
        &night,
        &fog_off,
        &ocean,
        2.4,
        false,
    )?;
    let (_, twi_rgba, _) = pass.execute_environment_scene(
        &make_frame(twilight.sun_dir, twilight.sun_intensity, 2.4),
        &instances,
        &materials,
        &opaque_draws,
        &water_draws,
        &fx_draws,
        inv_vp_cols,
        &twilight,
        &fog_on,
        &ocean,
        2.4,
        false,
    )?;
    let (night_rep, night_rgba, _) = pass.execute_environment_scene(
        &make_frame(night.sun_dir, night.sun_intensity, 2.4),
        &instances,
        &materials,
        &opaque_draws,
        &water_draws,
        &fx_draws,
        inv_vp_cols,
        &night,
        &fog_on,
        &ocean,
        2.4,
        false,
    )?;

    fs::write(
        out_dir.join("env_day.png"),
        encode_rgba8_png(&day_rgba, width, height)?,
    )?;
    fs::write(
        out_dir.join("env_twilight.png"),
        encode_rgba8_png(&twi_rgba, width, height)?,
    )?;
    fs::write(
        out_dir.join("env_night.png"),
        encode_rgba8_png(&night_rgba, width, height)?,
    )?;
    for (name, bytes) in extras {
        fs::write(out_dir.join(name), bytes)?;
    }

    let repeat_ssim = compute_rgba8_ssim(&day_rgba, &day_repeat_rgba, width, height)?.ssim;
    let day_twi_ssim = compute_rgba8_ssim(&day_rgba, &twi_rgba, width, height)?.ssim;
    let day_night_ssim = compute_rgba8_ssim(&day_rgba, &night_rgba, width, height)?.ssim;
    let fog_ssim = compute_rgba8_ssim(&night_rgba, &night_nofog_rgba, width, height)?.ssim;

    if repeat_ssim < 0.9999 {
        anyhow::bail!("repeat determinism SSIM too low: {repeat_ssim:.6}");
    }
    if day_twi_ssim >= 0.95 {
        anyhow::bail!("day vs twilight SSIM too high: {day_twi_ssim:.6}");
    }
    if day_night_ssim >= 0.90 {
        anyhow::bail!("day vs night SSIM too high: {day_night_ssim:.6}");
    }
    if fog_ssim >= 0.99 {
        anyhow::bail!("froxel fog delta SSIM too high: {fog_ssim:.6}");
    }
    if night_rep.vvl_errors > 0 || night_rep.vvl_warnings > 0 {
        anyhow::bail!(
            "Vulkan validation issues: errors={}, warnings={}",
            night_rep.vvl_errors,
            night_rep.vvl_warnings
        );
    }

    let payload = serde_json::json!({
        "phase": "7-D",
        "shader_suite": {
            "shaders_compiled": suite.shaders_compiled,
            "slang_modules": suite.slang_modules.len(),
            "glsl_modules": suite.glsl_modules.len(),
            "max_push_constant_bytes": suite.max_push_constant_bytes,
        },
        "render_graph_passes": compiled_rg.report.execution_order,
        "day_report": day_rep,
        "repeat_golden_ssim": repeat_ssim,
        "day_vs_twilight_ssim": day_twi_ssim,
        "day_vs_night_ssim": day_night_ssim,
        "fog_delta_ssim": fog_ssim,
        "vvl_errors": night_rep.vvl_errors,
        "vvl_warnings": night_rep.vvl_warnings,
    });
    let json = serde_json::to_string_pretty(&payload)?;
    fs::write(out_dir.join("phase7d_report.json"), &json)?;
    println!("{json}");
    Ok(())
}
