//! Phase 7-C verification: 8-shader lighting suite, Deferred Decals, Dynamic Cubemap IBL,
//! GTAO/Bent-Normal, SSR, SSGI, 5 ShadingModelIds, and 128+ dynamic point lights.

use anyhow::Result;
use core_math::{Mat4, Transform, Vec3};
use engine_pipeline::cook_shd::{
    compile_phase7b_core_binaries, compile_phase7c_core_binaries, compile_phase7c_shader_suite,
};
use engine_render::{
    DeferredDecalFeature, DeferredDecalGpu, DeferredLightingFeature, DeferredLightingPass,
    DeferredLightingUniform, DpsmShadowAtlasLayout, DynamicLightProbeFeature, GlobalFrameUniform,
    InstanceDataGpu, LightDataGpu, LightProbeScheduler, MaterialDataGpu, Phase7cShaderBlobs,
    RenderGraph, SHADING_DEFAULT_LIT, SHADING_FOLIAGE, SHADING_STYLIZED_TOON,
    SHADING_SUBSURFACE_FACE, SHADING_UNLIT, ScreenSpaceGiConfig, ScreenSpaceGiFeature,
    ShaderBinaryPair, ShadowCsmDpsmFeature, build_procedural_box_mesh,
    build_procedural_checker_texture, build_procedural_cylinder_mesh,
    build_procedural_hammer_fighter_mesh, build_texel_snapped_csm_cascades, compute_rgba8_ssim,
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

fn extract_frustum_planes_lh_rev_z(vp: &Mat4) -> [[f32; 4]; 6] {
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

pub fn run_phase7c_verify(shaders_dir: Option<PathBuf>, out_dir: PathBuf) -> Result<()> {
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

    // 1. Compile & reflect all 8 Phase 7-C GLSL lighting shaders.
    let suite = compile_phase7c_shader_suite(&shaders_root)?;
    if suite.shaders_compiled != 8
        || !suite.diagnostics.is_empty()
        || suite.max_push_constant_bytes > 128
    {
        anyhow::bail!(
            "Phase 7-C shader suite failed: count={}, max_pc={}, diags={:?}",
            suite.shaders_compiled,
            suite.max_push_constant_bytes,
            suite.diagnostics
        );
    }
    let b7b = compile_phase7b_core_binaries(&shaders_root)?;
    let b7c = compile_phase7c_core_binaries(&shaders_root)?;

    // 2. Verify all 5 Phase 7-C RenderFeatures + CSM/DPSM/Probe CPU math.
    let (width, height) = (640u32, 360u32);
    let csm = build_texel_snapped_csm_cascades(
        Vec3::new(0.45, 0.78, 0.42),
        Vec3::new(0.0, 5.5, -14.0),
        0.2,
        160.0,
        0.65,
        2048,
    );
    let dpsm = DpsmShadowAtlasLayout::new(1024, 256);
    assert_eq!(dpsm.max_lights, 8);
    assert!(dpsm.tile_uv_rect(0, false).is_some() && dpsm.tile_uv_rect(0, true).is_some());
    let mut probe_sched = LightProbeScheduler::default();
    assert!(probe_sched.should_rebuild(0.25));
    probe_sched.mark_rebuilt(0.25);
    assert!(!probe_sched.should_rebuild(0.255));
    assert!(probe_sched.should_rebuild(0.55));

    let mut rg = RenderGraph::new();
    rg.add_feature(ShadowCsmDpsmFeature::default());
    rg.add_feature(DynamicLightProbeFeature::default());
    rg.add_feature(DeferredDecalFeature {
        enabled: true,
        width,
        height,
        active_decal_count: 4,
    });
    rg.add_feature(ScreenSpaceGiFeature {
        enabled: true,
        width,
        height,
        config: ScreenSpaceGiConfig::default(),
    });
    rg.add_feature(DeferredLightingFeature {
        enabled: true,
        width,
        height,
        ddgi_lite_enabled: false,
        ray_query_enabled: false,
    });
    let compiled_rg = rg.compile();
    if compiled_rg.report.execution_order.len() != 5 {
        anyhow::bail!(
            "expected 5 active Phase 7-C RenderGraph passes, got {:?}",
            compiled_rg.report.execution_order
        );
    }

    // 3. Spin up DeferredLightingPass (640x360, 128 dynamic lights, 4 decals).
    let gb_std = ShaderBinaryPair {
        vertex_spirv: b7b.standard_vs.spirv_words,
        vertex_entry: b7b.standard_vs.entry_point,
        fragment_spirv: b7b.standard_fs.spirv_words,
        fragment_entry: b7b.standard_fs.entry_point,
    };
    let blobs = Phase7cShaderBlobs {
        gbuffer_standard: &gb_std,
        minz_spv: &b7b.generate_min_z_cs.spirv_words,
        cull_spv: &b7b.hiz_cull_cs.spirv_words,
        decal_spv: &b7c.deferred_decal_cs.spirv_words,
        gtao_spv: &b7c.gtao_bent_normal_cs.spirv_words,
        ssr_spv: &b7c.ssr_trace_cs.spirv_words,
        ssgi_spv: &b7c.ssgi_trace_cs.spirv_words,
        blend_cube_spv: &b7c.blend_cube_map_cs.spirv_words,
        convolve_cube_spv: &b7c.convolve_cube_map_cs.spirv_words,
        prefilter_cube_spv: &b7c.prefilter_cube_map_cs.spirv_words,
        deferred_lit_spv: &b7c.deferred_lighting_cs.spirv_words,
    };
    let mut pass = DeferredLightingPass::new_headless(width, height, 64, 16, 128, &blobs)?;

    let mesh_slab = pass.append_mesh(&build_procedural_box_mesh([1.6, 0.25, 1.6], 0.0))?;
    let mesh_pillar = pass.append_mesh(&build_procedural_cylinder_mesh(0.55, 2.6, 1.3, 16))?;
    let mesh_box = pass.append_mesh(&build_procedural_box_mesh([0.75, 0.75, 0.75], 0.0))?;
    let mesh_hero = pass.append_mesh(&build_procedural_hammer_fighter_mesh([0.92, 0.74, 0.28]))?;

    let tex_floor = pass.register_texture(&build_procedural_checker_texture(
        64,
        8,
        [175, 170, 162, 255],
        [98, 96, 94, 255],
    ))?;
    let tex_metal = pass.register_texture(&build_procedural_checker_texture(
        64,
        16,
        [230, 195, 115, 255],
        [165, 130, 62, 255],
    ))?;

    // 6 materials covering all 5 ShadingModelIds + glossy reflective floor.
    let materials = vec![
        // 0: Reflective glossy floor (DefaultLit) -> crisp SSR reflections!
        MaterialDataGpu {
            base_color_factor: [0.72, 0.74, 0.78, 1.0],
            pbr_shading: [0.18, 0.35, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_floor, 1, 2, 0],
            ..Default::default()
        },
        // 1: Metallic Gold Hero (DefaultLit)
        MaterialDataGpu {
            base_color_factor: [0.95, 0.76, 0.30, 1.0],
            pbr_shading: [0.22, 0.90, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_metal, 1, 2, 0],
            ..Default::default()
        },
        // 2: Subsurface Face
        MaterialDataGpu {
            base_color_factor: [0.92, 0.70, 0.58, 1.0],
            pbr_shading: [0.46, 0.0, 1.0, SHADING_SUBSURFACE_FACE],
            textures_0: [0, 1, 2, 0],
            ..Default::default()
        },
        // 3: Foliage
        MaterialDataGpu {
            base_color_factor: [0.34, 0.78, 0.38, 1.0],
            pbr_shading: [0.72, 0.0, 1.0, SHADING_FOLIAGE],
            textures_0: [0, 1, 2, 0],
            ..Default::default()
        },
        // 4: Stylized Toon
        MaterialDataGpu {
            base_color_factor: [0.32, 0.58, 0.96, 1.0],
            pbr_shading: [0.30, 0.15, 1.0, SHADING_STYLIZED_TOON],
            textures_0: [0, 1, 2, 0],
            ..Default::default()
        },
        // 5: Unlit Emissive Beacon (drives visible SSGI bounce!)
        MaterialDataGpu {
            base_color_factor: [0.95, 0.42, 0.12, 1.0],
            emissive_factor_intensity: [0.95, 0.45, 0.12, 0.85],
            pbr_shading: [0.45, 0.0, 1.0, SHADING_UNLIT],
            textures_0: [0, 1, 2, 0],
            ..Default::default()
        },
    ];

    let cam_pos = Vec3::new(0.0, 4.4, -10.8);
    let view = core_math::look_at_lh(
        &Vec3::zeros(),
        &(Vec3::new(0.0, 0.7, 1.2) - cam_pos),
        &Vec3::y(),
    );
    let proj =
        core_math::perspective_lh_reverse_z_vk(width as f32 / height as f32, 52.0, 0.2, 160.0);
    let vp = proj * view;
    let inv_vp = vp.try_inverse().expect("VP matrix must be invertible");
    let frustum_planes = extract_frustum_planes_lh_rev_z(&vp);

    let frame = GlobalFrameUniform {
        view_proj_cam_rel: mat4_to_cols(&vp),
        prev_view_proj_cam_rel: mat4_to_cols(&vp),
        view_cam_rel: mat4_to_cols(&view),
        sun_dir_intensity: [0.45, 0.78, -0.32, 1.35],
        camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, 1.0],
        jitter_curr_prev: [0.0; 4],
        wind_dir_strength: [0.85, 1.4, 0.52, 0.12],
        screen_size_inv: [
            width as f32,
            height as f32,
            1.0 / width as f32,
            1.0 / height as f32,
        ],
    };

    let mut instances = Vec::new();
    let mut push_inst =
        |pos: Vec3, yaw: f32, slice: engine_render::MeshArenaSlice, mat_idx: u32, rad: f32| {
            let tf = Transform::from_position_euler_yzx(pos - cam_pos, 0.0, yaw, 0.0);
            let idx = instances.len() as u32;
            instances.push(InstanceDataGpu {
                camera_relative_model: tf.to_cols_array_2d(),
                prev_camera_relative_model: tf.to_cols_array_2d(),
                bounds_center_radius: [
                    pos.x - cam_pos.x,
                    pos.y - cam_pos.y + 0.5,
                    pos.z - cam_pos.z,
                    rad,
                ],
                mesh_material_skin: [mat_idx, 0, 0, 1.0_f32.to_bits()],
                draw_cmd_template: [
                    slice.index_count,
                    slice.first_index,
                    slice.vertex_offset as u32,
                    idx,
                ],
            });
        };

    // 5x4 tiled arena floor at y = -0.25 (top surface at y = 0.0).
    for gz in -1..=3 {
        for gx in -2..=2 {
            push_inst(
                Vec3::new(gx as f32 * 3.2, -0.25, gz as f32 * 3.2),
                0.0,
                mesh_slab,
                0,
                2.5,
            );
        }
    }
    // Showcase all 5 ShadingModelIds across the foreground/midground arc.
    push_inst(Vec3::new(-4.8, 0.0, 0.2), 0.2, mesh_pillar, 3, 2.0); // Foliage
    push_inst(Vec3::new(-2.4, 0.75, 1.4), 0.45, mesh_box, 2, 1.5); // SubsurfaceFace
    push_inst(Vec3::new(0.0, 0.0, 0.0), 0.25, mesh_hero, 1, 2.0); // DefaultLit Metallic Gold
    push_inst(Vec3::new(2.4, 0.0, 1.4), -0.3, mesh_pillar, 4, 2.0); // StylizedToon
    push_inst(Vec3::new(4.8, 0.75, 0.2), -0.2, mesh_box, 5, 1.5); // Unlit Emissive Beacon
    push_inst(Vec3::new(-3.2, 0.0, 5.2), 0.0, mesh_pillar, 1, 2.0);
    push_inst(Vec3::new(0.0, 0.0, 6.2), 0.0, mesh_pillar, 2, 2.0);
    push_inst(Vec3::new(3.2, 0.0, 5.2), 0.0, mesh_pillar, 4, 2.0);

    // 4 prominent projected deferred decals on the arena floor.
    let decals = vec![
        DeferredDecalGpu::axis_aligned(
            [-3.2 - cam_pos.x, -cam_pos.y, -1.6 - cam_pos.z],
            [1.65, 1.0, 1.65],
            [0.95, 0.16, 0.10],
            0.92,
            0.75,
            0.0,
            0,
            0.25,
        ),
        DeferredDecalGpu::axis_aligned(
            [-cam_pos.x, -cam_pos.y, -2.1 - cam_pos.z],
            [1.75, 1.0, 1.75],
            [0.12, 0.88, 0.98],
            0.90,
            0.30,
            0.5,
            0,
            0.25,
        ),
        DeferredDecalGpu::axis_aligned(
            [3.2 - cam_pos.x, -cam_pos.y, -1.6 - cam_pos.z],
            [1.65, 1.0, 1.65],
            [0.98, 0.65, 0.08],
            0.90,
            0.55,
            0.2,
            0,
            0.25,
        ),
        DeferredDecalGpu::axis_aligned(
            [-cam_pos.x, -cam_pos.y, 3.2 - cam_pos.z],
            [2.4, 1.0, 2.0],
            [0.90, 0.22, 0.82],
            0.85,
            0.60,
            0.1,
            0,
            0.25,
        ),
    ];

    // 128 dynamic point lights orbiting the arena in vivid colors.
    let mut lights = Vec::with_capacity(128);
    for i in 0..128u32 {
        let ang = (i as f32 / 64.0) * std::f32::consts::TAU;
        let ring = if i < 64 { 3.6 } else { 6.6 };
        let y = if i % 2 == 0 { 1.1 } else { 1.8 };
        let lp = Vec3::new(ang.cos() * ring, y, ang.sin() * ring + 1.4) - cam_pos;
        let color = match i % 4 {
            0 => [1.0, 0.28, 0.12],
            1 => [0.16, 0.74, 1.0],
            2 => [0.98, 0.78, 0.18],
            _ => [0.80, 0.28, 1.0],
        };
        lights.push(LightDataGpu {
            position_radius: [lp.x, lp.y, lp.z, 6.2],
            color_intensity: [color[0], color[1], color[2], 0.45],
            dir_type: [0.0, -1.0, 0.0, 0.0],
        });
    }

    let make_lit_u = |n_lights: u32| DeferredLightingUniform {
        view_proj_cam_rel: mat4_to_cols(&vp),
        inv_view_proj_cam_rel: mat4_to_cols(&inv_vp),
        sun_dir_intensity: [0.45, 0.78, -0.32, 0.48],
        sun_color_exposure: [1.0, 0.90, 0.76, 1.05],
        moon_dir_intensity: [-0.55, 0.42, 0.58, 0.30],
        moon_color_ibl: [0.48, 0.65, 1.0, 0.38],
        screen_size_inv: frame.screen_size_inv,
        gi_flags: [0.85, 0.78, 0.95, 2.2],
        light_count: n_lights,
        enable_contact_shadow: 1,
        debug_view: 0,
        pad: 0,
    };
    let gi_cfg = ScreenSpaceGiConfig::default();

    // 4. Execute baseline, determinism repeat, decal ablation, and light ablation.
    let (report, aovs, base_rgba) = pass.execute_deferred_scene(
        &frame,
        &instances,
        &materials,
        frustum_planes,
        mat4_to_cols(&inv_vp),
        &decals,
        &lights,
        &make_lit_u(lights.len() as u32),
        &gi_cfg,
        0.55,
        1,
    )?;
    let (_, _, repeat_rgba) = pass.execute_deferred_scene(
        &frame,
        &instances,
        &materials,
        frustum_planes,
        mat4_to_cols(&inv_vp),
        &decals,
        &lights,
        &make_lit_u(lights.len() as u32),
        &gi_cfg,
        0.55,
        1,
    )?;
    let (_, _, nodec_rgba) = pass.execute_deferred_scene(
        &frame,
        &instances,
        &materials,
        frustum_planes,
        mat4_to_cols(&inv_vp),
        &[],
        &lights,
        &make_lit_u(lights.len() as u32),
        &gi_cfg,
        0.55,
        1,
    )?;
    let (_, _, nolit_rgba) = pass.execute_deferred_scene(
        &frame,
        &instances,
        &materials,
        frustum_planes,
        mat4_to_cols(&inv_vp),
        &decals,
        &[],
        &make_lit_u(0),
        &gi_cfg,
        0.55,
        1,
    )?;

    for (name, bytes) in &aovs {
        fs::write(out_dir.join(name), bytes)?;
    }

    let repeat_ssim = compute_rgba8_ssim(&base_rgba, &repeat_rgba, width, height)?.ssim;
    let decal_ssim = compute_rgba8_ssim(&base_rgba, &nodec_rgba, width, height)?.ssim;
    let lights_ssim = compute_rgba8_ssim(&base_rgba, &nolit_rgba, width, height)?.ssim;

    if repeat_ssim < 0.9999 {
        anyhow::bail!("repeat determinism SSIM too low: {repeat_ssim:.6}");
    }
    if decal_ssim >= 0.998 {
        anyhow::bail!("deferred decals had insufficient visual delta: ssim={decal_ssim:.6}");
    }
    if lights_ssim >= 0.98 {
        anyhow::bail!("128 dynamic lights had insufficient visual delta: ssim={lights_ssim:.6}");
    }
    if report.vvl_errors > 0 || report.vvl_warnings > 0 {
        anyhow::bail!(
            "Vulkan validation issues: errors={}, warnings={}",
            report.vvl_errors,
            report.vvl_warnings
        );
    }

    let payload = serde_json::json!({
        "phase": "7-C",
        "shader_suite": {
            "shaders_compiled": suite.shaders_compiled,
            "glsl_modules": suite.glsl_modules.len(),
            "max_push_constant_bytes": suite.max_push_constant_bytes,
        },
        "render_graph_passes": compiled_rg.report.execution_order,
        "csm_split_depths_m": csm.split_depths_m,
        "dpsm_max_lights": dpsm.max_lights,
        "deferred_report": report,
        "repeat_golden_ssim": repeat_ssim,
        "decal_delta_ssim": decal_ssim,
        "lights_delta_ssim": lights_ssim,
        "vvl_errors": report.vvl_errors,
        "vvl_warnings": report.vvl_warnings,
    });
    let json = serde_json::to_string_pretty(&payload)?;
    fs::write(out_dir.join("phase7c_report.json"), &json)?;
    println!("{json}");
    Ok(())
}
