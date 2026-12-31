//! Phase 7-A verification command: executable `RenderGraph`, dual-resolution,
//! `L1VramPool` real transient aliasing, dedicated transfer `VkQueue` + timeline semaphore,
//! and live `2D`/`2DArray`/`3D`/`Cube` AOV Inspector (`ADR-008`, `ADR-010`).

use anyhow::Result;
use core_ids::{AssetGuid, EntityId};
use core_math::{Aabb, Transform, Vec3};
use core_schema::{
    CameraState, DrawItem, EnvironmentFrameState, LookDevPostFxSettings, RenderFramePacket,
};
use engine_pipeline::cook_shd::{
    compile_aov_inspector, compile_default_static_pbr, compile_lookdev_postfx,
};
use engine_render::{
    AovChannelMode, AovInspectConfig, MaterialParams, RendererConfig, ShaderBinaryPair, VkRenderer,
    build_procedural_box_mesh, build_procedural_checker_texture,
    build_procedural_hammer_fighter_mesh, compute_rgba8_ssim,
};
use std::fs;
use std::path::PathBuf;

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

fn is_non_blank(rgba: &[u8]) -> bool {
    let mut min_l = 255u8;
    let mut max_l = 0u8;
    for px in rgba.chunks_exact(4).step_by(7) {
        let l = ((u16::from(px[0]) + u16::from(px[1]) + u16::from(px[2])) / 3) as u8;
        min_l = min_l.min(l);
        max_l = max_l.max(l);
    }
    max_l.saturating_sub(min_l) > 8
}

pub fn run_phase7a_verify(shaders_dir: Option<PathBuf>, out_dir: PathBuf) -> Result<()> {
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

    let (vs, fs_shd) = compile_default_static_pbr(&shaders_root)?;
    let postfx_cs = compile_lookdev_postfx(&shaders_root)?;
    let aov_cs = compile_aov_inspector(&shaders_root)?;

    let mut renderer = VkRenderer::new_headless(
        &RendererConfig {
            app_name: "ubuntunux-phase7a-verify".to_owned(),
            width: 640,
            height: 360,
            enable_validation: true,
            prefer_discrete_gpu: true,
            clear_color: [0.08, 0.13, 0.21, 1.0],
        },
        &ShaderBinaryPair {
            vertex_spirv: vs.spirv_words,
            vertex_entry: vs.entry_point,
            fragment_spirv: fs_shd.spirv_words,
            fragment_entry: fs_shd.entry_point,
        },
    )?;
    renderer.attach_lookdev_postfx(&postfx_cs.spirv_words, &postfx_cs.entry_point)?;
    renderer.attach_aov_inspector(&aov_cs.spirv_words, &aov_cs.entry_point)?;
    renderer.register_aov_demo_targets()?;

    // Register procedural hero + ground so phase7a-verify runs cleanly without external fixtures.
    let ground_mesh = build_procedural_box_mesh([12.0, 0.25, 12.0], -0.25);
    let fighter_mesh = build_procedural_hammer_fighter_mesh([0.92, 0.72, 0.26]);
    let checker_tex =
        build_procedural_checker_texture(64, 8, [185, 165, 130, 255], [95, 82, 68, 255]);
    let g_ground_m = AssetGuid::from_logical_path("meshes/p7a_ground.proc");
    let g_hero_m = AssetGuid::from_logical_path("meshes/p7a_hero.proc");
    let g_tex = AssetGuid::from_logical_path("textures/p7a_checker.proc");
    let g_ground_mat = AssetGuid::from_logical_path("mats/p7a_ground.matinst");
    let g_hero_mat = AssetGuid::from_logical_path("mats/p7a_hero.matinst");
    renderer.register_mesh(g_ground_m, &ground_mesh)?;
    renderer.register_mesh(g_hero_m, &fighter_mesh)?;
    renderer.register_texture(g_tex, &checker_tex)?;
    renderer.register_material(
        g_ground_mat,
        MaterialParams {
            base_color_factor: [0.46, 0.52, 0.40, 1.0],
            roughness: 0.85,
            metallic: 0.0,
            ambient_strength: 0.85,
        },
        Some(g_tex),
    )?;
    renderer.register_material(
        g_hero_mat,
        MaterialParams {
            base_color_factor: [0.95, 0.78, 0.34, 1.0],
            roughness: 0.35,
            metallic: 0.65,
            ambient_strength: 0.9,
        },
        None,
    )?;

    let make_packet = |aspect: f32| {
        let cam = CameraState {
            position: Vec3::new(0.0, 2.2, -4.8),
            target: Vec3::new(0.0, 1.0, 0.0),
            up: Vec3::y(),
            fov_deg: 55.0,
            near: 0.1,
            far: 200.0,
            aspect,
        };
        RenderFramePacket {
            tick: 7,
            alpha: 1.0,
            camera: cam.clone(),
            environment: EnvironmentFrameState {
                time_of_day_hours: 15.5,
                sun_direction: Vec3::new(0.45, 0.75, 0.48),
                sun_intensity: 1.2,
                fog_density: 0.004,
                ocean_enabled: false,
                sea_level_y: 0.0,
                ..EnvironmentFrameState::default()
            },
            opaque_draws: vec![
                make_draw(
                    EntityId::new(0, 1),
                    g_ground_m,
                    g_ground_mat,
                    &Transform::IDENTITY,
                    ground_mesh.local_aabb,
                    &cam.position,
                ),
                make_draw(
                    EntityId::new(1, 1),
                    g_hero_m,
                    g_hero_mat,
                    &Transform::from_position_euler_yzx(Vec3::new(0.0, 0.0, 0.0), 0.0, 0.5, 0.0),
                    fighter_mesh.local_aabb,
                    &cam.position,
                ),
            ],
            transparent_draws: Vec::new(),
            skin_matrices: Vec::new(),
            ui_primitives: Vec::new(),
            debug_primitives: Vec::new(),
            sprites_2d: Vec::new(),
            tile_chunks_2d: Vec::new(),
            lookdev: LookDevPostFxSettings {
                exposure: 1.05,
                fog_scattering: 0.18,
                ..LookDevPostFxSettings::default()
            },
            halton_jitter_px: core_math::halton_2_3(7),
        }
    };

    // 1. Dedicated Transfer Queue + Timeline Semaphore benchmark.
    let transfer_bench = renderer.benchmark_async_transfer(262_144)?;
    if transfer_bench.graphics_stall_ms != 0.0 {
        anyhow::bail!(
            "unexpected graphics queue stall: {}",
            transfer_bench.graphics_stall_ms
        );
    }

    // 2. Dual-Resolution 0.67x internal / 640x360 display render.
    renderer.set_render_scale(0.67)?;
    let dr_067 = renderer.dual_resolution();
    let (iw_067, ih_067) = dr_067.internal_extent();
    if iw_067 != 429 || ih_067 != 241 {
        anyhow::bail!("expected 0.67x internal extent (429, 241), got ({iw_067}, {ih_067})");
    }
    if dr_067.mip_lod_bias() >= -0.5 {
        anyhow::bail!(
            "expected negative mip LOD bias < -0.5, got {}",
            dr_067.mip_lod_bias()
        );
    }
    let pkt_640 = make_packet(640.0 / 360.0);
    let (_rgba_067, res_067) = renderer.render_offscreen_lookdev(&pkt_640)?;
    let stats_067 = renderer.last_render_graph_stats().clone();
    fs::write(out_dir.join("dual_res_067x.png"), &res_067.png_bytes)?;
    if stats_067.transient_saved_bytes == 0 {
        anyhow::bail!("expected real VRAM transient aliasing savings > 0");
    }
    if stats_067.passes_executed < 3 {
        anyhow::bail!(
            "expected >= 3 RenderGraph passes executed, got {}",
            stats_067.passes_executed
        );
    }

    // 3. Separate resize: 800x450 display keeping 0.67x -> (536, 302), then 1.0x native.
    renderer.resize_offscreen(800, 450)?;
    let dr_800 = renderer.dual_resolution();
    let (iw_800, ih_800) = dr_800.internal_extent();
    if iw_800 != 536 || ih_800 != 302 {
        anyhow::bail!("expected 800x450@0.67x internal (536, 302), got ({iw_800}, {ih_800})");
    }
    let pkt_800 = make_packet(800.0 / 450.0);
    let (_rgba_800_067, res_800_067) = renderer.render_offscreen_lookdev(&pkt_800)?;
    fs::write(
        out_dir.join("dual_res_800x450_067x.png"),
        &res_800_067.png_bytes,
    )?;

    renderer.set_render_scale(1.0)?;
    let dr_native = renderer.dual_resolution();
    if dr_native.mip_lod_bias().abs() > 1e-5 {
        anyhow::bail!(
            "expected 0.0 mip LOD bias at 1.0x scale, got {}",
            dr_native.mip_lod_bias()
        );
    }
    let (rgba_native, res_native) = renderer.render_offscreen_lookdev(&pkt_800)?;
    fs::write(
        out_dir.join("dual_res_800x450_100x.png"),
        &res_native.png_bytes,
    )?;
    let ssim_scaled_vs_native = compute_rgba8_ssim(&_rgba_800_067, &rgba_native, 800, 450)?;

    // 4. Live AOV Inspector across all 4 view types at 640x360.
    renderer.resize_offscreen(640, 360)?;
    let available_targets = renderer.list_aov_targets();
    let aov_cases = [
        ("internal_color", "aov_2d.png"),
        ("aov_demo_2d_array", "aov_2d_array.png"),
        ("aov_demo_3d_froxel", "aov_3d.png"),
        ("aov_demo_cube_ibl", "aov_cube.png"),
    ];
    let mut aov_reports = Vec::new();
    let mut aov_images: Vec<Vec<u8>> = Vec::new();
    for (target_name, filename) in aov_cases {
        renderer.set_aov_inspect_config(AovInspectConfig {
            enabled: true,
            target_name: target_name.to_owned(),
            mip_level: 0,
            slice_or_layer: None,
            channel_mode: AovChannelMode::Rgba,
            range_min: 0.0,
            range_max: 1.0,
            pip_rect: None,
        });
        let (rgba, res) = renderer.render_offscreen_lookdev(&pkt_640)?;
        if !is_non_blank(&rgba) {
            anyhow::bail!("AOV target '{target_name}' rendered blank");
        }
        let path = out_dir.join(filename);
        fs::write(&path, &res.png_bytes)?;
        aov_reports.push(serde_json::json!({
            "target": target_name,
            "file": filename,
            "gpu_ms": res.telemetry.total_gpu_ms,
            "passes": res.telemetry.passes,
        }));
        aov_images.push(rgba);
    }
    // Confirm 2DArray vs 3D vs Cube outputs are visually distinct.
    let ssim_arr_vs_3d = compute_rgba8_ssim(&aov_images[1], &aov_images[2], 640, 360)?;
    let ssim_3d_vs_cube = compute_rgba8_ssim(&aov_images[2], &aov_images[3], 640, 360)?;
    if ssim_arr_vs_3d.ssim > 0.99 || ssim_3d_vs_cube.ssim > 0.99 {
        anyhow::bail!(
            "AOV targets appear identical: arr_vs_3d={}, 3d_vs_cube={}",
            ssim_arr_vs_3d.ssim,
            ssim_3d_vs_cube.ssim
        );
    }

    let (vvl_errors, vvl_warnings) = renderer.validation_counts();
    let report = serde_json::json!({
        "phase": "7-A",
        "device_name": renderer.device_name(),
        "transfer_benchmark": transfer_bench,
        "dual_res_067x": {
            "internal_extent": [iw_067, ih_067],
            "display_extent": [640, 360],
            "mip_lod_bias": dr_067.mip_lod_bias(),
            "stats": stats_067,
            "gpu_ms": res_067.telemetry.total_gpu_ms,
            "passes": res_067.telemetry.passes,
        },
        "dual_res_resize_800x450": {
            "internal_067x": [iw_800, ih_800],
            "scaled_vs_native_ssim": ssim_scaled_vs_native.ssim,
        },
        "aov_targets_registered": available_targets,
        "aov_captures": aov_reports,
        "aov_distinctness": {
            "array_vs_3d_ssim": ssim_arr_vs_3d.ssim,
            "froxel_3d_vs_cube_ssim": ssim_3d_vs_cube.ssim,
        },
        "vvl_errors": vvl_errors,
        "vvl_warnings": vvl_warnings,
    });
    let json = serde_json::to_string_pretty(&report)?;
    fs::write(out_dir.join("phase7a_report.json"), &json)?;
    println!("{json}");

    if vvl_errors > 0 || vvl_warnings > 0 {
        anyhow::bail!("Vulkan validation issues: errors={vvl_errors}, warnings={vvl_warnings}");
    }
    Ok(())
}
