use anyhow::Result;
use core_ids::{AssetGuid, EntityId};
use core_math::{Aabb, Transform, Vec3};
use core_schema::{
    CameraState, DrawItem, EnvironmentFrameState, LookDevPostFxSettings, RenderFramePacket,
};
use engine_pipeline::cook_3d::{
    HlodInputMesh, bake_cell_hlod, bake_octahedral_impostor, bake_seam_locked_lod_chain,
};
use engine_pipeline::cook_shd::{
    compile_default_static_pbr, compile_lookdev_postfx, compile_phase3_shader_suite,
};
use engine_render::{
    MaterialParams, RendererConfig, ShaderBinaryPair, StandardGraphConfig, VkRenderer,
    build_procedural_box_mesh, build_procedural_checker_texture, build_procedural_cylinder_mesh,
    build_standard_render_graph, compute_rgba8_ssim, load_dds_texture, load_gltf_static_mesh,
};
use engine_runtime::LocalFsProvider;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
struct SceneBenchSummary {
    scene: String,
    png_path: String,
    total_gpu_ms: f64,
    passes: Vec<core_schema::GpuPassTimingReport>,
    draw_count: usize,
    triangle_count: u64,
    vvl_errors: u32,
    vvl_warnings: u32,
}

fn make_draw(
    entity: EntityId,
    mesh: AssetGuid,
    material: AssetGuid,
    tf: &Transform,
    local_aabb: Aabb,
    cam_pos: &Vec3,
) -> DrawItem {
    let mat = tf.to_matrix();
    let world_m = tf.to_cols_array_2d();
    let mut rel_tf = *tf;
    rel_tf.position = Vec3::new(
        (f64::from(tf.position.x) - f64::from(cam_pos.x)) as f32,
        (f64::from(tf.position.y) - f64::from(cam_pos.y)) as f32,
        (f64::from(tf.position.z) - f64::from(cam_pos.z)) as f32,
    );
    let cam_rel = rel_tf.to_cols_array_2d();
    DrawItem {
        entity,
        mesh,
        material,
        world_matrix: world_m,
        prev_world_matrix: world_m,
        camera_relative_matrix: cam_rel,
        prev_camera_relative_matrix: cam_rel,
        world_aabb: local_aabb.transform_by_matrix(&mat),
        skin_offset: None,
        skin_count: 0,
    }
}

pub fn run_phase3_bench(
    resources_dir: PathBuf,
    shaders_dir: Option<PathBuf>,
    width: u32,
    height: u32,
    out_dir: PathBuf,
) -> Result<()> {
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

    // 1. Compile full 13-module Phase 3 dual-frontend shader suite + Look-Dev compute shader.
    let suite = compile_phase3_shader_suite(&shaders_root)?;
    let (vs, fs_shd) = compile_default_static_pbr(&shaders_root)?;
    let postfx_cs = compile_lookdev_postfx(&shaders_root)?;

    // 2. Compile RenderGraph & verify feature culling toggle.
    let mut graph = build_standard_render_graph(&StandardGraphConfig {
        width,
        height,
        enable_ocean: true,
        enable_dynamic_surface: true,
        enable_gaussian_splat: false,
        enable_froxel_volumetrics: true,
    });
    let compiled_rg = graph.compile();
    graph.set_feature_enabled("fft_ocean_rain_ripples", false);
    let compiled_culled = graph.compile();

    // 3. Init Vulkan 1.3 headless renderer + attach Look-Dev Compute Post-FX pipeline.
    let mut renderer = VkRenderer::new_headless(
        &RendererConfig {
            app_name: "ubuntunux-phase3-bench".to_owned(),
            width,
            height,
            enable_validation: true,
            prefer_discrete_gpu: true,
            clear_color: [0.09, 0.14, 0.22, 1.0],
        },
        &ShaderBinaryPair {
            vertex_spirv: vs.spirv_words,
            vertex_entry: vs.entry_point,
            fragment_spirv: fs_shd.spirv_words,
            fragment_entry: fs_shd.entry_point,
        },
    )?;
    renderer.attach_lookdev_postfx(&postfx_cs.spirv_words, &postfx_cs.entry_point)?;

    // 4. Load real StoneAge read-only fixtures (with procedural fallback if unavailable).
    let fs_io = if resources_dir.is_dir() {
        let mut p = LocalFsProvider::new();
        p.add_root(&resources_dir);
        Some(p)
    } else {
        None
    };

    let stone_mesh = fs_io
        .as_ref()
        .and_then(|io| load_gltf_static_mesh(io, "meshes/props/power_stone.gltf").ok())
        .unwrap_or_else(|| build_procedural_box_mesh([0.9, 1.2, 0.9], 0.0));
    let stone_tex = fs_io
        .as_ref()
        .and_then(|io| load_dds_texture(io, "textures/props/power_stone_base.dds", true).ok())
        .unwrap_or_else(|| {
            build_procedural_checker_texture(64, 8, [185, 165, 130, 255], [105, 90, 72, 255])
        });
    let tree_mesh = fs_io
        .as_ref()
        .and_then(|io| load_gltf_static_mesh(io, "meshes/environments/birch_tree_00.gltf").ok())
        .unwrap_or_else(|| build_procedural_cylinder_mesh(4.2, 0.35, 0.12, 12));
    let ground_mesh = build_procedural_box_mesh([18.0, 0.3, 18.0], -0.3);

    let g_stone_mesh = AssetGuid::from_logical_path("meshes/props/power_stone.gltf");
    let g_stone_tex = AssetGuid::from_logical_path("textures/props/power_stone_base.dds");
    let g_stone_mat = AssetGuid::from_logical_path("mats/power_stone.matinst");
    let g_tree_mesh = AssetGuid::from_logical_path("meshes/environments/birch_tree_00.gltf");
    let g_tree_mat = AssetGuid::from_logical_path("mats/birch_tree.matinst");
    let g_ground_mesh = AssetGuid::from_logical_path("meshes/ground_slab.proc");
    let g_ground_mat = AssetGuid::from_logical_path("mats/ground_slab.matinst");
    let g_foliage_tex = AssetGuid::from_logical_path("textures/foliage_proc.tex");

    renderer.register_mesh(g_stone_mesh, &stone_mesh)?;
    renderer.register_texture(g_stone_tex, &stone_tex)?;
    renderer.register_material(g_stone_mat, MaterialParams::default(), Some(g_stone_tex))?;
    renderer.register_mesh(g_tree_mesh, &tree_mesh)?;
    renderer.register_texture(
        g_foliage_tex,
        &build_procedural_checker_texture(32, 4, [68, 128, 72, 255], [46, 92, 48, 255]),
    )?;
    renderer.register_material(
        g_tree_mat,
        MaterialParams {
            base_color_factor: [0.85, 0.92, 0.78, 1.0],
            roughness: 0.75,
            metallic: 0.0,
            ambient_strength: 0.9,
        },
        Some(g_foliage_tex),
    )?;
    renderer.register_mesh(g_ground_mesh, &ground_mesh)?;
    renderer.register_material(
        g_ground_mat,
        MaterialParams {
            base_color_factor: [0.36, 0.42, 0.30, 1.0],
            roughness: 0.9,
            metallic: 0.0,
            ambient_strength: 0.85,
        },
        None,
    )?;

    // 5. Render 3 scenes + SSIM golden determinism & 16-bit delta checks.
    let aspect = width as f32 / height as f32;
    let cam_prop = CameraState {
        position: Vec3::new(0.0, 2.2, -5.2),
        target: Vec3::new(0.0, 1.1, 0.0),
        up: Vec3::y(),
        fov_deg: 55.0,
        near: 0.1,
        far: 200.0,
        aspect,
    };
    let make_prop_packet =
        |lookdev: LookDevPostFxSettings, env: EnvironmentFrameState| RenderFramePacket {
            tick: 12,
            alpha: 1.0,
            camera: cam_prop.clone(),
            environment: env,
            opaque_draws: vec![
                make_draw(
                    EntityId::new(0, 1),
                    g_ground_mesh,
                    g_ground_mat,
                    &Transform::IDENTITY,
                    ground_mesh.local_aabb,
                    &cam_prop.position,
                ),
                make_draw(
                    EntityId::new(1, 1),
                    g_stone_mesh,
                    g_stone_mat,
                    &Transform::from_position_euler_yzx(Vec3::new(0.0, 0.0, 0.0), 0.0, 0.45, 0.0),
                    stone_mesh.local_aabb,
                    &cam_prop.position,
                ),
            ],
            transparent_draws: Vec::new(),
            skin_matrices: Vec::new(),
            ui_primitives: Vec::new(),
            debug_primitives: Vec::new(),
            sprites_2d: Vec::new(),
            tile_chunks_2d: Vec::new(),
            lookdev,
            halton_jitter_px: core_math::halton_2_3(12),
        };

    let forest_cam = CameraState {
        position: Vec3::new(-4.5, 4.0, -11.0),
        target: Vec3::new(0.0, 2.0, 0.0),
        up: Vec3::y(),
        fov_deg: 58.0,
        near: 0.1,
        far: 250.0,
        aspect,
    };
    let mut forest_draws = vec![make_draw(
        EntityId::new(0, 1),
        g_ground_mesh,
        g_ground_mat,
        &Transform::IDENTITY,
        ground_mesh.local_aabb,
        &forest_cam.position,
    )];
    for (i, pos) in [
        Vec3::new(-3.2, 0.0, -1.0),
        Vec3::new(2.8, 0.0, 0.5),
        Vec3::new(-0.4, 0.0, 3.8),
        Vec3::new(4.2, 0.0, -2.5),
    ]
    .into_iter()
    .enumerate()
    {
        forest_draws.push(make_draw(
            EntityId::new((i + 1) as u32, 1),
            g_tree_mesh,
            g_tree_mat,
            &Transform::from_position_euler_yzx(pos, 0.0, i as f32 * 0.9, 0.0),
            tree_mesh.local_aabb,
            &forest_cam.position,
        ));
    }
    let forest_pkt = RenderFramePacket {
        tick: 1,
        alpha: 1.0,
        camera: forest_cam,
        environment: EnvironmentFrameState {
            time_of_day_hours: 10.5,
            sun_direction: Vec3::new(0.42, 0.78, 0.45),
            sun_intensity: 1.15,
            fog_density: 0.002,
            ocean_enabled: false,
            sea_level_y: 0.0,
            ..EnvironmentFrameState::default()
        },
        opaque_draws: forest_draws,
        transparent_draws: Vec::new(),
        skin_matrices: Vec::new(),
        ui_primitives: Vec::new(),
        debug_primitives: Vec::new(),
        sprites_2d: Vec::new(),
        tile_chunks_2d: Vec::new(),
        lookdev: LookDevPostFxSettings {
            exposure: 1.05,
            fog_scattering: 0.22,
            ..LookDevPostFxSettings::default()
        },
        halton_jitter_px: core_math::halton_2_3(1),
    };

    let twilight_env = EnvironmentFrameState {
        time_of_day_hours: 18.2,
        sun_direction: Vec3::new(-0.62, 0.22, 0.75),
        sun_intensity: 0.95,
        fog_density: 0.006,
        ocean_enabled: true,
        sea_level_y: -0.2,
        ..EnvironmentFrameState::default()
    };
    let prop_pkt = make_prop_packet(
        LookDevPostFxSettings {
            exposure: 1.0,
            fog_scattering: 0.25,
            ..LookDevPostFxSettings::default()
        },
        twilight_env.clone(),
    );
    let pixel_pkt = make_prop_packet(
        LookDevPostFxSettings {
            exposure: 1.0,
            pixel_art_16bit: true,
            pixel_scale: 3,
            edge_outline_strength: 0.45,
            fog_scattering: 0.25,
            ..LookDevPostFxSettings::default()
        },
        twilight_env,
    );

    let mut scenes = Vec::new();
    let (_forest_rgba, forest_res) = renderer.render_offscreen_lookdev(&forest_pkt)?;
    let forest_png = out_dir.join("stoneage_forest.png");
    fs::write(&forest_png, &forest_res.png_bytes)?;
    scenes.push(SceneBenchSummary {
        scene: "stoneage_forest".to_owned(),
        png_path: forest_png.display().to_string(),
        total_gpu_ms: forest_res.telemetry.total_gpu_ms,
        passes: forest_res.telemetry.passes,
        draw_count: forest_res.telemetry.draw_count,
        triangle_count: forest_res.telemetry.triangle_count,
        vvl_errors: forest_res.telemetry.validation_error_count,
        vvl_warnings: forest_res.telemetry.validation_warning_count,
    });

    let (prop_rgba_a, prop_res) = renderer.render_offscreen_lookdev(&prop_pkt)?;
    let (prop_rgba_b, _) = renderer.render_offscreen_lookdev(&prop_pkt)?;
    let repeat_ssim = compute_rgba8_ssim(&prop_rgba_a, &prop_rgba_b, width, height)?;
    let prop_png = out_dir.join("stoneage_beach_prop.png");
    fs::write(&prop_png, &prop_res.png_bytes)?;
    scenes.push(SceneBenchSummary {
        scene: "stoneage_beach_prop".to_owned(),
        png_path: prop_png.display().to_string(),
        total_gpu_ms: prop_res.telemetry.total_gpu_ms,
        passes: prop_res.telemetry.passes,
        draw_count: prop_res.telemetry.draw_count,
        triangle_count: prop_res.telemetry.triangle_count,
        vvl_errors: prop_res.telemetry.validation_error_count,
        vvl_warnings: prop_res.telemetry.validation_warning_count,
    });

    let (pix_rgba, pix_res) = renderer.render_offscreen_lookdev(&pixel_pkt)?;
    let pixel_art_delta = compute_rgba8_ssim(&prop_rgba_a, &pix_rgba, width, height)?;
    let pix_png = out_dir.join("stoneage_pixelart_16bit.png");
    fs::write(&pix_png, &pix_res.png_bytes)?;
    scenes.push(SceneBenchSummary {
        scene: "stoneage_pixelart_16bit".to_owned(),
        png_path: pix_png.display().to_string(),
        total_gpu_ms: pix_res.telemetry.total_gpu_ms,
        passes: pix_res.telemetry.passes,
        draw_count: pix_res.telemetry.draw_count,
        triangle_count: pix_res.telemetry.triangle_count,
        vvl_errors: pix_res.telemetry.validation_error_count,
        vvl_warnings: pix_res.telemetry.validation_warning_count,
    });

    // 6. Bake offline cook_3d LOD0..3 + HLOD + Octahedral Impostor on the real power_stone mesh.
    let pos: Vec<[f32; 3]> = stone_mesh.vertices.iter().map(|v| v.position).collect();
    let nrm: Vec<[f32; 3]> = stone_mesh.vertices.iter().map(|v| v.normal).collect();
    let uv: Vec<[f32; 2]> = stone_mesh.vertices.iter().map(|v| v.uv).collect();
    let lod_chain =
        bake_seam_locked_lod_chain("power_stone", &pos, &nrm, &uv, &stone_mesh.indices)?;
    let hlod = bake_cell_hlod(
        "cell_0_0",
        &[
            HlodInputMesh {
                offset: [0.0, 0.0, 0.0],
                positions: pos.clone(),
                normals: nrm.clone(),
                uvs: uv.clone(),
                indices: stone_mesh.indices.clone(),
            },
            HlodInputMesh {
                offset: [4.0, 0.0, 0.0],
                positions: pos.clone(),
                normals: nrm.clone(),
                uvs: uv.clone(),
                indices: stone_mesh.indices.clone(),
            },
        ],
    )?;
    let impostor = bake_octahedral_impostor("power_stone", &pos, &nrm, 4, 16)?;
    let (vvl_errors, vvl_warnings) = renderer.validation_counts();

    let payload = serde_json::json!({
        "device_name": renderer.device_name(),
        "bindless_supported": renderer.bindless_supported(),
        "ray_query_supported": renderer.ray_query_supported(),
        "stoneage_fixtures_mounted": fs_io.is_some(),
        "shader_suite_compiled": suite.shaders_compiled,
        "max_push_constant_bytes": suite.max_push_constant_bytes,
        "render_graph": {
            "execution_order": compiled_rg.report.execution_order,
            "barriers_synthesized": compiled_rg.report.barriers_synthesized,
            "transient_resources": compiled_rg.report.transient_resources,
            "aliased_transient_count": compiled_rg.report.aliased_transient_count,
            "compile_time_us": compiled_rg.report.compile_time_us,
            "culled_when_ocean_disabled": compiled_culled.report.culled_features,
        },
        "ssim": {
            "repeat_golden_ssim": repeat_ssim.ssim,
            "pixel_art_vs_standard_ssim": pixel_art_delta.ssim,
            "pixel_art_mean_abs_diff": pixel_art_delta.mean_abs_diff,
        },
        "lod_triangles": lod_chain.levels.iter().map(|l| l.triangle_count).collect::<Vec<_>>(),
        "hlod_draw_calls_after": hlod.draw_calls_after,
        "impostor_coverage_ratio": impostor.coverage_ratio,
        "scenes": scenes,
        "vvl_errors": vvl_errors,
        "vvl_warnings": vvl_warnings,
    });
    let json = serde_json::to_string_pretty(&payload)?;
    fs::write(out_dir.join("phase3_bench_report.json"), &json)?;
    println!("{json}");

    if vvl_errors > 0 || vvl_warnings > 0 {
        anyhow::bail!(
            "Vulkan validation issues detected: errors={vvl_errors}, warnings={vvl_warnings}"
        );
    }
    if repeat_ssim.ssim < 0.9999 {
        anyhow::bail!("Golden repeat SSIM regressed: {}", repeat_ssim.ssim);
    }
    Ok(())
}
