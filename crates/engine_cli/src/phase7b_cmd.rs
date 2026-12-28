//! Phase 7-B verification: 14-shader G-Buffer + Hi-Z suite, 1,024-instance GPU-Driven
//! Indirect Draw (`vkCmdDrawIndexedIndirectCount`), Global `Set 0` Bindless + `MaterialData` SSBO,
//! 4-MRT G-Buffer + non-zero `SceneVelocity` (rigid + wind foliage), and `DynamicSurfaceStampFeature`.

use anyhow::Result;
use core_math::{Mat4, Transform, Vec3};
use engine_pipeline::cook_shd::{compile_phase7b_core_binaries, compile_phase7b_shader_suite};
use engine_render::{
    DynamicSurfaceStampFeature, DynamicSurfaceStampRequest, GBufferIndirectPass,
    GlobalFrameUniform, InstanceDataGpu, MaterialDataGpu, RenderFeature, RenderGraph,
    SHADING_DEFAULT_LIT, SHADING_FOLIAGE, SHADING_STYLIZED_TOON, SHADING_SUBSURFACE_FACE,
    SHADING_UNLIT, ShaderBinaryPair, build_procedural_box_mesh, build_procedural_checker_texture,
    build_procedural_cylinder_mesh, build_procedural_hammer_fighter_mesh,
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
    // Gribb-Hartmann planes for row-vector/col-major clip matrix in Vulkan [0..1] depth.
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
        norm(add(r3, r0)), // Left
        norm(sub(r3, r0)), // Right
        norm(add(r3, r1)), // Bottom
        norm(sub(r3, r1)), // Top
        norm(r2),          // Near (Reversed-Z: z >= 0 -> actually far in rev-z, keep both safe)
        norm(sub(r3, r2)), // Far (w - z >= 0)
    ]
}

pub fn run_phase7b_verify(shaders_dir: Option<PathBuf>, out_dir: PathBuf) -> Result<()> {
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

    // 1. Compile & reflect all 14 Phase 7-B shaders (6 Slang G-Buffer pairs + 2 Hi-Z GLSL compute).
    let suite = compile_phase7b_shader_suite(&shaders_root)?;
    if suite.shaders_compiled != 14
        || !suite.diagnostics.is_empty()
        || suite.max_push_constant_bytes > 128
    {
        anyhow::bail!(
            "Phase 7-B shader suite failed: count={}, max_pc={}, diags={:?}",
            suite.shaders_compiled,
            suite.max_push_constant_bytes,
            suite.diagnostics
        );
    }
    let bins = compile_phase7b_core_binaries(&shaders_root)?;

    // 2. Initialize GBufferIndirectPass (640x360, 1,024+ instances, Global Bindless Set 0).
    let (width, height) = (640u32, 360u32);
    let total_instances = 1024usize;
    let mut pass = GBufferIndirectPass::new_headless(
        width,
        height,
        total_instances + 4, // +1 extra slot for foliage wind test
        16,
        &ShaderBinaryPair {
            vertex_spirv: bins.standard_vs.spirv_words,
            vertex_entry: bins.standard_vs.entry_point,
            fragment_spirv: bins.standard_fs.spirv_words,
            fragment_entry: bins.standard_fs.entry_point,
        },
        Some(&ShaderBinaryPair {
            vertex_spirv: bins.foliage_vs.spirv_words,
            vertex_entry: bins.foliage_vs.entry_point,
            fragment_spirv: bins.foliage_fs.spirv_words,
            fragment_entry: bins.foliage_fs.entry_point,
        }),
        &bins.generate_min_z_cs.spirv_words,
        &bins.generate_min_z_cs.entry_point,
        &bins.hiz_cull_cs.spirv_words,
        &bins.hiz_cull_cs.entry_point,
    )?;

    // 3. Append 3 distinct meshes into the single unified GeometryArena.
    let mesh_box = pass.append_mesh(&build_procedural_box_mesh([0.55, 0.55, 0.55], 0.0))?;
    let mesh_pillar = pass.append_mesh(&build_procedural_cylinder_mesh(1.8, 0.35, 0.25, 12))?;
    let mesh_hero = pass.append_mesh(&build_procedural_hammer_fighter_mesh([0.9, 0.72, 0.28]))?;
    let slices = [mesh_box, mesh_pillar, mesh_hero];

    // 4. Register bindless textures & 8 diverse MaterialDataGpu SSBO entries.
    let tex_checker_a = pass.register_texture(&build_procedural_checker_texture(
        64,
        8,
        [210, 185, 145, 255],
        [105, 88, 70, 255],
    ))?;
    let tex_checker_b = pass.register_texture(&build_procedural_checker_texture(
        64,
        8,
        [90, 165, 110, 255],
        [45, 95, 58, 255],
    ))?;
    let tex_checker_c = pass.register_texture(&build_procedural_checker_texture(
        64,
        8,
        [120, 150, 225, 255],
        [55, 78, 130, 255],
    ))?;

    let materials = vec![
        MaterialDataGpu {
            base_color_factor: [0.95, 0.75, 0.28, 1.0],
            pbr_shading: [0.28, 0.85, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_checker_a, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.42, 0.76, 0.45, 1.0],
            pbr_shading: [0.78, 0.0, 1.0, SHADING_FOLIAGE],
            textures_0: [tex_checker_b, 1, 2, 0],
            surface_params_0: [0.2, 0.0, 0.25, 0.0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.85, 0.42, 0.36, 1.0],
            pbr_shading: [0.55, 0.10, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_checker_a, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.92, 0.72, 0.62, 1.0],
            pbr_shading: [0.48, 0.0, 1.0, SHADING_SUBSURFACE_FACE],
            textures_0: [0, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.35, 0.55, 0.95, 1.0],
            pbr_shading: [0.35, 0.65, 1.0, SHADING_STYLIZED_TOON],
            textures_0: [tex_checker_c, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [1.0, 0.55, 0.12, 1.0],
            emissive_factor_intensity: [1.0, 0.45, 0.10, 2.5],
            pbr_shading: [0.5, 0.0, 1.0, SHADING_UNLIT],
            textures_0: [0, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.68, 0.64, 0.60, 1.0],
            pbr_shading: [0.88, 0.05, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_checker_a, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.24, 0.88, 0.76, 1.0],
            pbr_shading: [0.32, 0.45, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_checker_c, 1, 2, 0],
            ..Default::default()
        },
    ];

    // 5. Build Camera-Relative frame uniform & 1,024 instances (~128 behind camera to prove culling).
    let cam_pos = Vec3::new(0.0, 9.5, -18.0);
    let view = core_math::look_at_lh(
        &Vec3::zeros(),
        &(Vec3::new(0.0, 0.5, 10.0) - cam_pos),
        &Vec3::y(),
    );
    let proj =
        core_math::perspective_lh_reverse_z_vk(width as f32 / height as f32, 55.0, 0.2, 180.0);
    let vp = proj * view;
    let frustum_planes = extract_frustum_planes_lh_rev_z(&vp);

    let frame = GlobalFrameUniform {
        view_proj_cam_rel: mat4_to_cols(&vp),
        prev_view_proj_cam_rel: mat4_to_cols(&vp),
        view_cam_rel: mat4_to_cols(&view),
        sun_dir_intensity: [0.45, 0.78, 0.42, 1.2],
        camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, 2.35],
        jitter_curr_prev: [0.0, 0.0, 0.0, 0.0],
        wind_dir_strength: [0.85, 1.4, 0.52, 0.22],
        screen_size_inv: [
            width as f32,
            height as f32,
            1.0 / width as f32,
            1.0 / height as f32,
        ],
    };

    let mut instances = Vec::with_capacity(total_instances + 1);
    for i in 0..total_instances {
        let row = i / 32;
        let col = i % 32;
        let x = (col as f32 - 15.5) * 1.9;
        // Put last 4 rows behind the camera (-Z) to test GPU frustum culling.
        let z = if row >= 28 {
            -25.0 - (row - 28) as f32 * 4.0
        } else {
            (row as f32 - 3.0) * 2.1
        };
        let y = ((col as f32 * 0.35).sin() * (row as f32 * 0.31).cos()) * 0.6;
        let cur_tf = Transform::from_position_euler_yzx(
            Vec3::new(x, y, z) - cam_pos,
            0.0,
            (i as f32) * 0.23,
            0.0,
        );
        // First 200 visible instances move laterally to emit crisp non-zero SceneVelocity.
        let dx = if i % 4 == 0 { 0.45 } else { 0.0 };
        let prev_tf = Transform::from_position_euler_yzx(
            Vec3::new(x - dx, y, z) - cam_pos,
            0.0,
            (i as f32) * 0.23 - (if i % 4 == 0 { 0.12 } else { 0.0 }),
            0.0,
        );
        let slice = slices[i % slices.len()];
        let mat_idx = (i % materials.len()) as u32;
        instances.push(InstanceDataGpu {
            camera_relative_model: cur_tf.to_cols_array_2d(),
            prev_camera_relative_model: prev_tf.to_cols_array_2d(),
            bounds_center_radius: [x - cam_pos.x, y - cam_pos.y + 0.5, z - cam_pos.z, 1.35],
            mesh_material_skin: [mat_idx, 0, 0, 1.0_f32.to_bits()],
            draw_cmd_template: [
                slice.index_count,
                slice.first_index,
                slice.vertex_offset as u32,
                i as u32,
            ],
        });
    }

    // Extra swaying foliage hero instance at index 1024 rendered with `gbuffer_foliage_wind.slang`.
    let fol_idx = instances.len() as u32;
    let fol_tf =
        Transform::from_position_euler_yzx(Vec3::new(0.0, 0.2, -3.5) - cam_pos, 0.0, 0.0, 0.0);
    instances.push(InstanceDataGpu {
        camera_relative_model: fol_tf.to_cols_array_2d(),
        prev_camera_relative_model: fol_tf.to_cols_array_2d(),
        bounds_center_radius: [0.0 - cam_pos.x, 1.0 - cam_pos.y, -3.5 - cam_pos.z, 1.6],
        mesh_material_skin: [1, 0, 0, 1.0_f32.to_bits()], // material 1 = SHADING_FOLIAGE
        draw_cmd_template: [
            mesh_pillar.index_count,
            mesh_pillar.first_index,
            mesh_pillar.vertex_offset as u32,
            777,
        ],
    });

    // 6. Execute Cull -> 1 Indirect Draw -> 4-MRT G-Buffer -> Hi-Z Min-Z & dump AOVs.
    let (report, aovs) = pass.execute_and_capture_aovs(
        &frame,
        &instances[..total_instances], // cull exactly 1,024 instances in 1 indirect draw
        &materials,
        frustum_planes,
        0.2,
        1,
        None,
    )?;

    // Also run one frame with foliage wind pass to confirm non-zero wind velocity.
    let (fol_report, fol_aovs) = pass.execute_and_capture_aovs(
        &frame,
        &instances,
        &materials,
        frustum_planes,
        0.2,
        2,
        Some((mesh_pillar, fol_idx)),
    )?;

    for (name, bytes) in &fol_aovs {
        fs::write(out_dir.join(name), bytes)?;
    }
    let _ = aovs;

    // Confirm albedo vs normal vs material G-Buffer PNG outputs are distinct & non-trivial.
    let alb_bytes = &fol_aovs[0].1;
    let mat_bytes = &fol_aovs[1].1;
    let nrm_bytes = &fol_aovs[2].1;
    if alb_bytes == nrm_bytes || alb_bytes == mat_bytes || mat_bytes == nrm_bytes {
        anyhow::bail!("G-Buffer MRT PNGs must be distinct across albedo/material/normal");
    }
    let mrt_sizes = serde_json::json!({
        "gbuf_albedo_bytes": alb_bytes.len(),
        "gbuf_material_bytes": mat_bytes.len(),
        "gbuf_normal_bytes": nrm_bytes.len(),
        "gbuf_velocity_bytes": fol_aovs[3].1.len(),
        "hiz_mip0_bytes": fol_aovs[4].1.len(),
    });

    // 7. Verify DynamicSurfaceStampFeature clean-vs-dirty RenderGraph gate (zero cost when clean).
    let mut stamp = DynamicSurfaceStampFeature::new(256);
    assert!(!stamp.enabled());
    let mut g_clean = RenderGraph::new();
    g_clean.add_feature(stamp.clone());
    let c_clean = g_clean.compile();
    assert!(
        c_clean
            .report
            .culled_features
            .contains(&"dynamic_surface_stamp".to_owned())
    );
    stamp.mark_dirty(DynamicSurfaceStampRequest {
        target_id: "arena_floor".to_owned(),
        uv_center: [0.5, 0.5],
        uv_radius: 0.12,
        color_rgba: [0.85, 0.25, 0.1, 1.0],
        rotation_rad: 0.3,
    });
    assert!(stamp.enabled());
    let mut g_dirty = RenderGraph::new();
    g_dirty.add_feature(stamp.clone());
    let c_dirty = g_dirty.compile();
    assert!(
        c_dirty
            .report
            .execution_order
            .contains(&"dynamic_surface_stamp".to_owned())
    );
    stamp.clear_dirty();
    assert!(!stamp.enabled());

    if report.visible_instances == 0 || report.visible_instances >= report.total_instances {
        anyhow::bail!(
            "expected frustum culling to cull behind-camera instances: visible={}/{}",
            report.visible_instances,
            report.total_instances
        );
    }
    if fol_report.non_zero_velocity_pixels == 0 {
        anyhow::bail!("expected non-zero SceneVelocity pixels from moving/wind instances");
    }
    if fol_report.vvl_errors > 0 || fol_report.vvl_warnings > 0 {
        anyhow::bail!(
            "Vulkan validation issues: errors={}, warnings={}",
            fol_report.vvl_errors,
            fol_report.vvl_warnings
        );
    }

    let payload = serde_json::json!({
        "phase": "7-B",
        "shader_suite": {
            "shaders_compiled": suite.shaders_compiled,
            "slang_modules": suite.slang_modules.len(),
            "glsl_modules": suite.glsl_modules.len(),
            "max_push_constant_bytes": suite.max_push_constant_bytes,
        },
        "indirect_1024": report,
        "with_foliage_wind": fol_report,
        "mrt_distinctness": mrt_sizes,
        "dynamic_surface_stamp_gate_ok": true,
        "vvl_errors": fol_report.vvl_errors,
        "vvl_warnings": fol_report.vvl_warnings,
    });
    let json = serde_json::to_string_pretty(&payload)?;
    fs::write(out_dir.join("phase7b_report.json"), &json)?;
    println!("{json}");
    Ok(())
}
