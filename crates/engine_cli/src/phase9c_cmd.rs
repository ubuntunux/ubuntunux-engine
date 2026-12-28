//! Phase 9-C verification:
//! - Blender `.scenario` v2 cutscene runner (Catmull-Rom + hard cut, actor tracks, cues, `ControlMode` handover)
//! - Version-tolerant atomic Save/Options JSON IO (`#[serde(default)]`, unknown enum/fields, BLAKE3 tamper check)
//! - In-game `DebugConsoleOverlay` wired to `EngineCommand`/`EngineQuery`
//! - Optional `PipelinedTwoFrameRing` multithreaded Vulkan 1.3 execution (`120` frames, `0` deadlocks, VVL `0/0`).

use anyhow::Result;
use core_ids::{AssetGuid, EntityId};
use core_math::{Aabb, Transform, Vec3};
use core_schema::{
    CameraState, DrawItem, EnvironmentFrameState, LookDevPostFxSettings, RenderFramePacket,
};
use engine_pipeline::cook_shd::compile_default_static_pbr;
use engine_render::{
    RendererConfig, ShaderBinaryPair, build_procedural_box_mesh, build_procedural_checker_texture,
};
use engine_runtime::{
    DebugConsoleOverlay, ExecutionThreadingMode, GenericSaveState, LoopConfig, OptionsUpscalerMode,
    PersistenceStore, RunMode, SaveDifficulty, UserOptionsConfig, parse_options_tolerant,
    parse_save_tolerant, run_pipelined_two_frame_ring,
};
use serde::Serialize;
use sim_kits::scenario_coop::{ControlMode, ScenarioPlayer, parse_scenario_json};
use sim_world::{SimConfig, SimWorld};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
struct Phase9cVerifyReport {
    scenario_cues_fired: usize,
    scenario_saw_hard_cut: bool,
    scenario_input_blocked_during_cutscene: bool,
    scenario_handover_to_gameplay: bool,
    save_v1_unknown_enum_handled: bool,
    save_v3_unknown_fields_preserved: bool,
    save_checksum_roundtrip_verified: bool,
    save_tamper_rejected: bool,
    options_tolerant_verified: bool,
    console_commands_verified: bool,
    console_ui_quads: usize,
    console_ui_labels: usize,
    ring_frames_rendered: u64,
    ring_ticks_simulated: u64,
    ring_packets_submitted: u64,
    ring_deadlocks: u32,
    ring_avg_gpu_ms: f64,
    ring_device_name: String,
    vvl_errors: u32,
    vvl_warnings: u32,
}

fn find_shaders_dir() -> PathBuf {
    for cand in [
        PathBuf::from("ubuntunux_asset_manager/shaders"),
        PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager/shaders"),
    ] {
        if cand.is_dir() {
            return cand;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders")
}

pub fn run_phase9c_verify(out_dir: PathBuf) -> Result<()> {
    fs::create_dir_all(&out_dir)?;

    // 1. `.scenario` v2 cutscene playback + Catmull-Rom + hard cut + ControlMode handover.
    let scenario_json = br#"{
        "schema_version": 2,
        "scenario_id": "earth_demon_intro",
        "fps": 60.0,
        "duration_sec": 1.2,
        "control_mode_locks": [
            { "start_sec": 0.0, "end_sec": 1.19, "mode": "scenario_cutscene", "block_player_input": true }
        ],
        "camera_track": [
            { "time_sec": 0.0, "position": [0.0, 2.5, -12.0], "target": [0.0, 1.2, 0.0], "fov_deg": 55.0 },
            { "time_sec": 0.45, "position": [4.0, 3.0, -7.5], "target": [0.0, 1.5, 0.0], "fov_deg": 48.0 },
            { "time_sec": 0.85, "position": [-4.5, 2.2, -5.0], "target": [0.0, 1.4, 0.0], "fov_deg": 40.0, "is_cut": true },
            { "time_sec": 1.2, "position": [-2.0, 2.0, -6.0], "target": [0.0, 1.3, 0.0], "fov_deg": 50.0 }
        ],
        "actor_tracks": [
            {
                "actor_id": "allied_vanguard",
                "keys": [
                    { "time_sec": 0.0, "position": [0.0, 0.0, -3.0], "yaw_rad": 0.0, "anim_clip": "idle" },
                    { "time_sec": 1.2, "position": [0.0, 0.0, 1.0], "yaw_rad": 0.6, "anim_clip": "walk" }
                ]
            }
        ],
        "cues": [
            { "time_sec": 0.25, "name": "boss_roar_quake" },
            { "time_sec": 0.85, "name": "camera_cut_reveal" }
        ]
    }"#;
    let scenario_asset = parse_scenario_json(scenario_json)?;
    let mut player = ScenarioPlayer::start(scenario_asset);
    let mut cues_fired = 0usize;
    let mut saw_cut = false;
    let mut input_blocked_ok = true;
    let mut handed_over = false;
    for _ in 0..90 {
        let out = player.step(1.0 / 60.0);
        cues_fired += out.fired_cues.len();
        if out.camera.is_some_and(|c| c.is_cut) {
            saw_cut = true;
        }
        if out.handed_over_to_gameplay {
            handed_over = out.control_mode == ControlMode::Gameplay && !out.player_input_blocked;
            break;
        }
        if !out.player_input_blocked {
            input_blocked_ok = false;
        }
    }
    if cues_fired != 2 || !saw_cut || !input_blocked_ok || !handed_over {
        anyhow::bail!(
            "scenario check failed: cues={cues_fired}, cut={saw_cut}, blocked={input_blocked_ok}, handover={handed_over}"
        );
    }

    // 2. Version-tolerant Save & Options IO.
    let v1_bytes =
        br#"{"schema_version":1,"payload":{"slot_name":"legacy","difficulty":"nightmare_dlc"}}"#;
    let v1_save = parse_save_tolerant(v1_bytes)?;
    let save_v1_unknown_enum_handled = v1_save.payload.difficulty == SaveDifficulty::Unknown;

    let v3_bytes = br#"{
        "schema_version":3,
        "payload":{
            "slot_name":"main_slot",
            "scene_path":"assets/scenes/crater_lake_rim.scene",
            "difficulty":"hard",
            "future_guild_rank":7
        }
    }"#;
    let v3_save = parse_save_tolerant(v3_bytes)?;
    let save_v3_unknown_fields_preserved = v3_save
        .payload
        .unknown_fields
        .contains_key("future_guild_rank");
    let store = PersistenceStore::new(out_dir.join("saves"));
    store.save_atomic("main.save.json", 3, "golden_hammer", 600, &v3_save.payload)?;
    let loaded = store.load_tolerant::<GenericSaveState>("main.save.json", true)?;
    let save_checksum_roundtrip_verified = loaded.checksum_valid
        && loaded
            .envelope
            .payload
            .unknown_fields
            .contains_key("future_guild_rank");

    let tamper_path = out_dir.join("saves/tampered.save.json");
    let tampered = fs::read_to_string(out_dir.join("saves/main.save.json"))?
        .replace("\"main_slot\"", "\"altered\"");
    fs::write(&tamper_path, tampered)?;
    let save_tamper_rejected = store
        .load_tolerant::<GenericSaveState>("tampered.save.json", true)
        .is_err();

    let opt_bytes = br#"{"locale":"ko","upscaler_mode":"dlss_future","future_hdr_nits":1000}"#;
    let opts: UserOptionsConfig = parse_options_tolerant(opt_bytes)?;
    let options_tolerant_verified = opts.upscaler_mode == OptionsUpscalerMode::Unknown
        && opts.unknown_fields.contains_key("future_hdr_nits");
    store.save_atomic("options.json", 2, "golden_hammer", 0, &opts)?;

    if !(save_v1_unknown_enum_handled
        && save_v3_unknown_fields_preserved
        && save_checksum_roundtrip_verified
        && save_tamper_rejected
        && options_tolerant_verified)
    {
        anyhow::bail!("persistence tolerance checks failed");
    }

    // 3. In-game `DebugConsoleOverlay` wired to `EngineCommand`/`EngineQuery`.
    let mut world = SimWorld::new(SimConfig {
        seed: 9,
        fixed_dt_sec: 1.0 / 60.0,
    });
    let mut con = DebugConsoleOverlay::new();
    con.toggle();
    let r1 = con.execute_line("spawn hero 0.0 0.0 0.0", &mut world);
    let r2 = con.execute_line("tuning combat parry_window_ticks 9", &mut world);
    let r3 = con.execute_line("entities", &mut world);
    let r4 = con.execute_line("world", &mut world);
    let r5 = con.execute_line(r#"query {"query":"list_entities"}"#, &mut world);
    let (ui_quads, ui_labels) = con.render_ui_commands(640.0, 360.0);
    let console_commands_verified =
        r1.ok && r2.ok && r3.ok && r4.ok && r5.ok && world.entity_count() == 1;
    if !console_commands_verified || ui_quads.len() < 2 || ui_labels.is_empty() {
        anyhow::bail!("console verification failed");
    }

    // 4. `PipelinedTwoFrameRing` 120-frame real Vulkan 1.3 multithreaded run.
    let shaders_root = find_shaders_dir();
    let (vs, fs_sh) = compile_default_static_pbr(&shaders_root)?;
    let pair = ShaderBinaryPair {
        vertex_spirv: vs.spirv_words,
        vertex_entry: vs.entry_point,
        fragment_spirv: fs_sh.spirv_words,
        fragment_entry: fs_sh.entry_point,
    };
    let mesh_guid = AssetGuid::from_logical_path("meshes/p9c_cube.gltf");
    let mat_guid = AssetGuid::from_logical_path("materials/p9c_cube.matinst");
    let tex_guid = AssetGuid::from_logical_path("textures/p9c_checker.png");
    let loop_cfg = LoopConfig {
        title: "phase9c-ring".to_owned(),
        mode: RunMode::Headless,
        threading_mode: ExecutionThreadingMode::PipelinedTwoFrameRing,
        renderer: RendererConfig {
            app_name: "phase9c-ring".to_owned(),
            width: 320,
            height: 180,
            enable_validation: true,
            prefer_discrete_gpu: true,
            clear_color: [0.09, 0.11, 0.16, 1.0],
        },
        fixed_dt_sec: 1.0 / 60.0,
        max_frames: Some(120),
        install_signal_handler: false,
        ..LoopConfig::default()
    };

    let ring_rep = run_pipelined_two_frame_ring(
        &loop_cfg,
        pair,
        120,
        move |renderer| {
            let mesh = build_procedural_box_mesh([0.75, 0.75, 0.75], 0.75);
            let tex =
                build_procedural_checker_texture(64, 8, [230, 190, 90, 255], [70, 80, 96, 255]);
            renderer.register_mesh(mesh_guid, &mesh)?;
            renderer.register_texture(tex_guid, &tex)?;
            renderer.register_material(
                mat_guid,
                engine_render::MaterialParams::default(),
                Some(tex_guid),
            )?;
            Ok(())
        },
        move |tick, dt_sec, aspect| {
            let t = tick as f32 * dt_sec;
            let tf = Transform::from_position(Vec3::new((t * 2.0).sin() * 1.5, 0.0, 0.0));
            let m = tf.to_cols_array_2d();
            RenderFramePacket {
                tick,
                alpha: 1.0,
                camera: CameraState {
                    position: Vec3::new(0.0, 2.8, -6.5),
                    target: Vec3::new(0.0, 0.8, 0.0),
                    up: Vec3::y(),
                    fov_deg: 48.0,
                    aspect,
                    near: 0.2,
                    far: 100.0,
                },
                environment: EnvironmentFrameState::default(),
                opaque_draws: vec![DrawItem {
                    entity: EntityId::new(1, 1),
                    mesh: mesh_guid,
                    material: mat_guid,
                    world_matrix: m,
                    prev_world_matrix: m,
                    camera_relative_matrix: m,
                    prev_camera_relative_matrix: m,
                    world_aabb: Aabb::UNIT,
                    skin_offset: None,
                    skin_count: 0,
                }],
                transparent_draws: Vec::new(),
                skin_matrices: Vec::new(),
                ui_primitives: Vec::new(),
                debug_primitives: Vec::new(),
                sprites_2d: Vec::new(),
                tile_chunks_2d: Vec::new(),
                lookdev: LookDevPostFxSettings::default(),
                halton_jitter_px: [0.0, 0.0],
            }
        },
    )?;

    if ring_rep.frames_rendered != 120
        || ring_rep.ticks_simulated != 120
        || ring_rep.deadlocks != 0
        || ring_rep.vvl_errors != 0
        || ring_rep.vvl_warnings != 0
    {
        anyhow::bail!("PipelinedTwoFrameRing check failed: {ring_rep:?}");
    }

    let report = Phase9cVerifyReport {
        scenario_cues_fired: cues_fired,
        scenario_saw_hard_cut: saw_cut,
        scenario_input_blocked_during_cutscene: input_blocked_ok,
        scenario_handover_to_gameplay: handed_over,
        save_v1_unknown_enum_handled,
        save_v3_unknown_fields_preserved,
        save_checksum_roundtrip_verified,
        save_tamper_rejected,
        options_tolerant_verified,
        console_commands_verified,
        console_ui_quads: ui_quads.len(),
        console_ui_labels: ui_labels.len(),
        ring_frames_rendered: ring_rep.frames_rendered,
        ring_ticks_simulated: ring_rep.ticks_simulated,
        ring_packets_submitted: ring_rep.packets_submitted,
        ring_deadlocks: ring_rep.deadlocks,
        ring_avg_gpu_ms: ring_rep.avg_gpu_ms,
        ring_device_name: ring_rep.device_name,
        vvl_errors: ring_rep.vvl_errors,
        vvl_warnings: ring_rep.vvl_warnings,
    };
    let json = serde_json::to_string_pretty(&report)?;
    fs::write(out_dir.join("phase9c_verify.json"), &json)?;
    println!("{json}");
    Ok(())
}
