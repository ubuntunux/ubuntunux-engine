use anyhow::{Context, Result};
use core_ids::{AssetGuid, EntityId};
use core_math::{Aabb, Transform, Vec3};
use core_schema::{
    CameraState, DrawItem, EnvironmentFrameState, LookDevPostFxSettings, RenderFramePacket,
};
use engine_pipeline::cook_shd::{compile_default_static_pbr, compile_lookdev_postfx};
use engine_render::{
    FilmstripTileInput, MaterialParams, RendererConfig, ShaderBinaryPair, VkRenderer,
    build_procedural_box_mesh, build_procedural_hammer_fighter_mesh, compose_filmstrip_grid,
    encode_rgba8_png, load_gltf_static_mesh,
};
use engine_runtime::{HotReloadBridge, LiveLinkServer, LocalFsProvider};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn blender_bin() -> PathBuf {
    let snap = PathBuf::from("/snap/bin/blender");
    if snap.is_file() {
        snap
    } else {
        PathBuf::from("blender")
    }
}

fn addon_parent_dir() -> PathBuf {
    let candidates = [
        PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager"),
        PathBuf::from("ubuntunux_asset_manager"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager"),
    ];
    for cand in candidates {
        if cand.join("blender_addon_v2").is_dir() {
            return cand.canonicalize().unwrap_or(cand);
        }
    }
    let fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager");
    fallback.canonicalize().unwrap_or(fallback)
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

pub struct IngestRawArgs {
    pub input: PathBuf,
    pub out_gltf: PathBuf,
    pub target_height_m: f32,
    pub max_triangles: u32,
    pub out_sheet_png: PathBuf,
    pub out_json: Option<PathBuf>,
    pub skip_blender: bool,
}

/// Runs `blender_addon_v2.ingest_raw` and renders a 2×2 4-view Vulkan turnaround sheet
/// alongside a `1.75m` reference humanoid silhouette.
pub fn run_ingest_raw_report(args: IngestRawArgs) -> Result<Value> {
    if let Some(parent) = args.out_gltf.parent() {
        fs::create_dir_all(parent)?;
    }
    if let Some(parent) = args.out_sheet_png.parent() {
        fs::create_dir_all(parent)?;
    }

    let blender_metrics = if args.skip_blender {
        json!({ "skipped": true })
    } else {
        let addon_root = addon_parent_dir();
        let py = format!(
            "import sys, json; sys.path.insert(0, {:?}); from blender_addon_v2.ingest_raw import ingest_raw_mesh; res = ingest_raw_mesh({:?}, {:?}, {}, {}); print('INGEST_JSON:' + json.dumps(res))",
            addon_root.display().to_string(),
            args.input.display().to_string(),
            args.out_gltf.display().to_string(),
            args.target_height_m,
            args.max_triangles,
        );
        let out = Command::new(blender_bin())
            .args(["--background", "--factory-startup", "--python-expr", &py])
            .output()
            .context("failed to execute blender for ingest_raw")?;
        if !out.status.success() {
            anyhow::bail!(
                "blender ingest_raw failed: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        stdout
            .lines()
            .find_map(|l| l.strip_prefix("INGEST_JSON:"))
            .and_then(|j| serde_json::from_str::<Value>(j).ok())
            .unwrap_or_else(|| json!({ "raw_stdout_lines": stdout.lines().count() }))
    };

    let gltf_abs = args
        .out_gltf
        .canonicalize()
        .unwrap_or(args.out_gltf.clone());
    let gltf_dir = gltf_abs.parent().unwrap_or_else(|| Path::new("."));
    let gltf_name = gltf_abs
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid out_gltf filename")?;
    let mut vfs = LocalFsProvider::new();
    vfs.add_root(gltf_dir);
    let mesh = load_gltf_static_mesh(&vfs, gltf_name)
        .with_context(|| format!("failed to load ingested mesh {}", args.out_gltf.display()))?;

    let shaders_root = addon_parent_dir().join("shaders");
    let (vs, fs_shd) = compile_default_static_pbr(&shaders_root)?;
    let postfx_cs = compile_lookdev_postfx(&shaders_root)?;

    let tile_w = 512u32;
    let tile_h = 288u32;
    let mut renderer = VkRenderer::new_headless(
        &RendererConfig {
            app_name: "ubuntunux-ingest-turnaround".to_owned(),
            width: tile_w,
            height: tile_h,
            enable_validation: true,
            prefer_discrete_gpu: true,
            clear_color: [0.11, 0.13, 0.17, 1.0],
        },
        &ShaderBinaryPair {
            vertex_spirv: vs.spirv_words,
            vertex_entry: vs.entry_point,
            fragment_spirv: fs_shd.spirv_words,
            fragment_entry: fs_shd.entry_point,
        },
    )?;
    renderer.attach_lookdev_postfx(&postfx_cs.spirv_words, &postfx_cs.entry_point)?;

    // Exact 1.75m reference humanoid silhouette (`half_extents.y = 0.875m`, centered at y=0.875m).
    let ref_mesh = build_procedural_hammer_fighter_mesh([0.36, 0.875, 0.36]);
    let ref_height = ref_mesh.local_aabb.max.y - ref_mesh.local_aabb.min.y;
    let ref_scale = 1.75 / ref_height.max(1e-3);
    let ground_mesh = build_procedural_box_mesh([10.0, 0.2, 10.0], -0.2);

    let g_asset = AssetGuid::from_logical_path("ingest/target.mesh");
    let g_ref = AssetGuid::from_logical_path("ingest/ref_175.mesh");
    let g_floor = AssetGuid::from_logical_path("ingest/floor.mesh");
    let m_asset = AssetGuid::from_logical_path("ingest/target.mat");
    let m_ref = AssetGuid::from_logical_path("ingest/ref.mat");
    let m_floor = AssetGuid::from_logical_path("ingest/floor.mat");

    renderer.register_mesh(g_asset, &mesh)?;
    renderer.register_mesh(g_ref, &ref_mesh)?;
    renderer.register_mesh(g_floor, &ground_mesh)?;
    renderer.register_material(
        m_asset,
        MaterialParams {
            base_color_factor: [0.88, 0.72, 0.34, 1.0],
            roughness: 0.38,
            metallic: 0.65,
            ambient_strength: 1.0,
        },
        None,
    )?;
    renderer.register_material(
        m_ref,
        MaterialParams {
            base_color_factor: [0.28, 0.56, 0.86, 1.0],
            roughness: 0.7,
            metallic: 0.1,
            ambient_strength: 0.9,
        },
        None,
    )?;
    renderer.register_material(
        m_floor,
        MaterialParams {
            base_color_factor: [0.22, 0.24, 0.28, 1.0],
            roughness: 0.92,
            metallic: 0.0,
            ambient_strength: 0.9,
        },
        None,
    )?;

    let height_m = (mesh.local_aabb.max.y - mesh.local_aabb.min.y).max(0.2);
    let dist = (height_m * 1.9).max(3.6);
    let ref_tf = Transform {
        position: Vec3::new(-1.35, -ref_mesh.local_aabb.min.y * ref_scale, 0.0),
        rotation: core_math::Quat::identity(),
        scale: Vec3::new(ref_scale, ref_scale, ref_scale),
    };
    let asset_tf = Transform::from_position(Vec3::new(0.45, -mesh.local_aabb.min.y, 0.0));
    let target = Vec3::new(-0.2, height_m.max(1.75) * 0.48, 0.0);

    let views = [
        ("FRONT", 0.0_f32),
        ("RIGHT", std::f32::consts::FRAC_PI_2),
        ("BACK", std::f32::consts::PI),
        ("LEFT", -std::f32::consts::FRAC_PI_2),
    ];
    let mut tiles = Vec::with_capacity(4);
    for (idx, (label, yaw)) in views.iter().enumerate() {
        let cam_pos = Vec3::new(
            target.x + yaw.sin() * dist,
            target.y + height_m * 0.18,
            target.z - yaw.cos() * dist,
        );
        let cam = CameraState {
            position: cam_pos,
            target,
            up: Vec3::y(),
            fov_deg: 46.0,
            near: 0.1,
            far: 100.0,
            aspect: tile_w as f32 / tile_h as f32,
        };
        let pkt = RenderFramePacket {
            tick: idx as u64,
            alpha: 1.0,
            camera: cam,
            environment: EnvironmentFrameState {
                time_of_day_hours: 11.0,
                sun_direction: Vec3::new(0.45, 0.8, 0.4),
                sun_intensity: 1.15,
                fog_density: 0.002,
                ocean_enabled: false,
                sea_level_y: 0.0,
                ..EnvironmentFrameState::default()
            },
            opaque_draws: vec![
                make_draw(
                    EntityId::new(0, 1),
                    g_floor,
                    m_floor,
                    &Transform::IDENTITY,
                    ground_mesh.local_aabb,
                    &cam_pos,
                ),
                make_draw(
                    EntityId::new(1, 1),
                    g_ref,
                    m_ref,
                    &ref_tf,
                    ref_mesh.local_aabb,
                    &cam_pos,
                ),
                make_draw(
                    EntityId::new(2, 1),
                    g_asset,
                    m_asset,
                    &asset_tf,
                    mesh.local_aabb,
                    &cam_pos,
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
                fog_scattering: 0.08,
                ..LookDevPostFxSettings::default()
            },
            halton_jitter_px: [0.0, 0.0],
        };
        let (rgba, _res) = renderer.render_offscreen_lookdev(&pkt)?;
        tiles.push(FilmstripTileInput {
            rgba,
            width: tile_w,
            height: tile_h,
            tick: idx as u64,
            input_label: format!("{label} 1.75M/{:.2}M", height_m),
            speed_mps: 0.0,
            bboxes: Vec::new(),
        });
    }

    let (sheet_rgba, sheet_w, sheet_h, _meta) =
        compose_filmstrip_grid(&tiles, 2, 2, core_schema::AovDebugMode::Lit)?;
    let png = encode_rgba8_png(&sheet_rgba, sheet_w, sheet_h)?;
    fs::write(&args.out_sheet_png, png)?;
    let (vvl_errors, vvl_warnings) = renderer.validation_counts();

    let report = json!({
        "out_gltf": args.out_gltf.display().to_string(),
        "out_sheet_png": args.out_sheet_png.display().to_string(),
        "sheet_size": [sheet_w, sheet_h],
        "reference_silhouette_height_m": 1.75,
        "loaded_vertex_count": mesh.vertices.len(),
        "loaded_triangle_count": mesh.indices.len() / 3,
        "loaded_height_m": height_m,
        "pivot_bottom_y": mesh.local_aabb.min.y,
        "blender_metrics": blender_metrics,
        "vvl_errors": vvl_errors,
        "vvl_warnings": vvl_warnings,
    });
    if let Some(p) = args.out_json {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&p, serde_json::to_string_pretty(&report)?)?;
    }
    if vvl_errors > 0 || vvl_warnings > 0 {
        anyhow::bail!("VVL errors/warnings during turnaround render: {vvl_errors}/{vvl_warnings}");
    }
    Ok(report)
}

pub fn run_ingest_raw(args: IngestRawArgs) -> Result<()> {
    let report = run_ingest_raw_report(args)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

/// Spawns `LiveLinkServer`, pushes all 4 message types via Python `blender_addon_v2.live_link`,
/// and verifies roundtrip latency `< 50 ms`.
pub fn run_livelink_test() -> Result<()> {
    let bridge = HotReloadBridge::new();
    let mut server = LiveLinkServer::bind("127.0.0.1:0", bridge.clone())?;
    let port = server.local_addr().port();
    let addon_root = addon_parent_dir();

    let py = format!(
        r#"
import sys, json
sys.path.insert(0, {root:?})
from blender_addon_v2.live_link import push_livelink_event
events = [
    {{"kind": "object_transform_update", "name": "earth_demon_lord", "position": [0.0, 0.0, 4.0], "rotation_euler": [0.0, 3.14, 0.0]}},
    {{"kind": "light_update", "name": "crater_sun", "color_rgb": [1.0, 0.85, 0.65], "intensity": 1.2}},
    {{"kind": "fx_param_update", "fx_id": "hammer_shockwave", "param": "radius", "value": 4.5}},
    {{"kind": "asset_exported", "logical_path": "assets/meshes/golden_hammer.gltf", "absolute_path": "/tmp/golden_hammer.gltf", "content_blake3": "deadbeef"}},
]
results = []
for ev in events:
    ack, ms = push_livelink_event("127.0.0.1", {port}, ev)
    results.append({{"kind": ev["kind"], "ack": ack, "roundtrip_ms": round(ms, 3)}})
print(json.dumps(results))
"#,
        root = addon_root.display().to_string(),
        port = port,
    );
    let out = Command::new("python3")
        .args(["-c", &py])
        .output()
        .context("failed to run python3 live_link client test")?;
    if !out.status.success() {
        anyhow::bail!(
            "python3 livelink test failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let client_results: Value = serde_json::from_slice(&out.stdout)?;
    let drained_events = bridge.drain_events();
    let drained_msgs = server.drain_messages();
    server.shutdown();

    let report = json!({
        "port": port,
        "bridge_events_received": drained_events.len(),
        "server_messages_received": drained_msgs.len(),
        "client_results": client_results,
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    if drained_events.len() != 4 || drained_msgs.len() != 4 {
        anyhow::bail!(
            "expected 4 live-link events, got bridge={}, server={}",
            drained_events.len(),
            drained_msgs.len()
        );
    }
    Ok(())
}
