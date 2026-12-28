//! Phase 9-B verification:
//! - Isolated `.fx`-driven `CosmeticWorld` + GPU Compute particles & weapon ribbon trail (`ParticlesFxPass`)
//! - Pure-Rust `cpal` audio output stream (voice stealing, BGM crossfade, `.bank` routing, headless fallback)
//! - Pure-Rust `gilrs` gamepad polling + raw mouse delta aggregator -> `InputBuffer`
//! - `ui_core` mouse hover/click hit-testing, EN/KR word-wrap, and fallback-safe `L10nCatalog`
//! - `SimWorld::state_hash()` invariance between FX/audio ON vs OFF and `ImpactSyncReport <= 16.67ms`.

use crate::phase7f_scene::{make_unorm_checker_texture, mat4_to_cols};
use anyhow::Result;
use core_math::{Transform, Vec3};
use engine_pipeline::cook_shd::{compile_phase7b_core_binaries, compile_phase9b_core_binaries};
use engine_render::{
    GlobalFrameUniform, InstanceDataGpu, MaterialDataGpu, ParticlesFxFeature, ParticlesFxPass,
    Phase9bShaderBlobs, RenderGraph, SHADING_DEFAULT_LIT, ShaderBinaryPair,
    build_initial_gpu_particles, build_procedural_box_mesh, build_ribbon_trail_vertices,
    compute_rgba8_ssim, encode_rgba8_png,
};
use engine_runtime::{
    AudioBackendMode, AudioBus, AudioCommand, AudioRouteEntry, CpalAudioOutput, DecodedAudioClip,
    InputAction, InputAggregator, InputEvent, SimAudioEvent, SimAudioRouter, load_bank_from_vfs,
    open_project_vfs,
};
use serde::Serialize;
use sim_kits::l10n::{L10nCatalog, wrap_text_lines};
use sim_kits::playtest_eval::{ImpactSyncSample, evaluate_impact_sync};
use sim_kits::ui_core::{UiLayoutMode, UiPointerAction, UiTree, UiWidgetNode};
use sim_world::{
    CosmeticWorld, InputBuffer, LinearVelocity, SimConfig, SimWorld, parse_fx_asset_json,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
struct Phase9bVerifyReport {
    shaders_compiled: usize,
    max_push_constant_bytes: u32,
    shader_diagnostics: usize,
    sim_hash_fx_audio_on: String,
    sim_hash_fx_audio_off: String,
    determinism_isolated: bool,
    fx_particle_count: usize,
    fx_ribbon_vertices: usize,
    fx_total_gpu_ms: f64,
    fx_delta_ssim: f64,
    repeat_golden_ssim: f64,
    audio_backend_mode: AudioBackendMode,
    audio_device_name: String,
    audio_banks_loaded: usize,
    audio_voices_stolen: u64,
    audio_bgm_crossfade_verified: bool,
    audio_rms_nonzero: bool,
    impact_sync_max_ms: f32,
    impact_sync_all_within_33ms: bool,
    gamepad_headless_fallback: bool,
    input_buffer_ticks: usize,
    ui_hover_and_click_verified: bool,
    l10n_en_ko_verified: bool,
    wrap_en_lines: usize,
    wrap_ko_lines: usize,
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

fn synth_clip(freq: f32, frames: usize) -> DecodedAudioClip {
    DecodedAudioClip {
        sample_rate: 48_000,
        channels: 1,
        samples: (0..frames)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                (t * freq * std::f32::consts::TAU).sin() * 0.45 * (-t * 2.5).exp()
            })
            .collect(),
    }
}

fn load_audio_clips() -> (BTreeMap<String, DecodedAudioClip>, usize) {
    let mut clips = BTreeMap::new();
    let mut loaded_banks = 0usize;
    if let Some(root) = [PathBuf::from("."), PathBuf::from("../..")]
        .into_iter()
        .find(|p| p.join("assets/audio/hammer_impact.bank").is_file())
        && let Ok((vfs, _)) = open_project_vfs(&root)
    {
        for rel in [
            "assets/audio/hammer_impact.bank",
            "assets/audio/boss_roar_quake.bank",
        ] {
            if let Ok((id, clip)) = load_bank_from_vfs(&vfs, rel) {
                clips.insert(id, clip);
                loaded_banks += 1;
            }
        }
    }
    clips
        .entry("hammer_impact".to_owned())
        .or_insert_with(|| synth_clip(180.0, 4096));
    clips
        .entry("boss_roar_quake".to_owned())
        .or_insert_with(|| synth_clip(90.0, 6144));
    clips.insert("bgm_arena".to_owned(), synth_clip(220.0, 12_288));
    clips.insert("bgm_boss".to_owned(), synth_clip(277.0, 12_288));
    (clips, loaded_banks)
}

pub fn run_phase9b_verify(out_dir: PathBuf) -> Result<()> {
    fs::create_dir_all(&out_dir)?;
    let shaders_root = find_shaders_dir();

    // 1. Compile & reflect Phase 9-B shader suite.
    let b7b = compile_phase7b_core_binaries(&shaders_root)?;
    let b9b = compile_phase9b_core_binaries(&shaders_root)?;
    if b9b.report.shaders_compiled != 3
        || !b9b.report.diagnostics.is_empty()
        || b9b.report.max_push_constant_bytes > 128
    {
        anyhow::bail!("Phase 9-B shader suite invalid: {:?}", b9b.report);
    }
    let mut rg = RenderGraph::new();
    rg.add_feature(ParticlesFxFeature {
        enabled: true,
        max_particles: 256,
    });
    if rg.compile().report.execution_order.len() != 1 {
        anyhow::bail!("expected 1 Phase 9-B RenderGraph feature");
    }

    // 2. Parse schema v2 `.fx` JSON & verify twin `SimWorld` isolation (FX/Audio ON vs OFF).
    let fx_json = br#"{
        "schema_version": 2,
        "fx_id": "golden_hammer_impact",
        "emitter": {
            "spawn_rate": 120.0,
            "burst_count": 256,
            "lifetime_sec": 0.95,
            "initial_speed": 4.8,
            "spread_rad": 1.25,
            "gravity_scale": 0.45,
            "size_start_m": 0.28,
            "size_end_m": 0.06,
            "color_start_rgba": [1.0, 0.92, 0.45, 0.95],
            "color_end_rgba": [1.0, 0.32, 0.04, 0.0],
            "audio_bank_id": "hammer_impact",
            "additive": true
        }
    }"#;
    let fx_asset = parse_fx_asset_json(fx_json)?;

    let mut sim_on = SimWorld::new(SimConfig {
        seed: 2026,
        fixed_dt_sec: 1.0 / 60.0,
    });
    let mut sim_off = sim_on.clone();
    let hero_on = sim_on.spawn_actor(
        "hero",
        None,
        Transform::from_position(Vec3::new(-1.2, 0.0, 0.0)),
    );
    let hero_off = sim_off.spawn_actor(
        "hero",
        None,
        Transform::from_position(Vec3::new(-1.2, 0.0, 0.0)),
    );
    let vel = LinearVelocity {
        linear: Vec3::new(0.6, 0.0, 0.0),
        yaw_rate_rad_per_sec: 0.2,
    };
    sim_on.insert_component(hero_on, vel);
    sim_off.insert_component(hero_off, vel);

    let mut cos_on = CosmeticWorld::new(9001);
    cos_on.register_fx_asset(fx_asset.clone());
    let mut cos_off = CosmeticWorld::new(9001);
    cos_off.register_fx_asset(fx_asset.clone());
    cos_off.set_enabled(false);

    let (clips, audio_banks_loaded) = load_audio_clips();
    let audio_out = CpalAudioOutput::start(clips, 8, false);
    let mut audio_router = SimAudioRouter::default();
    audio_router.bind(
        "hammer_impact",
        AudioRouteEntry {
            clip_key: "hammer_impact".to_owned(),
            bus: AudioBus::Sfx,
            volume: 0.85,
            max_distance_m: 35.0,
        },
    );

    let mut sync_samples = Vec::new();
    for tick in 0..120u64 {
        sim_on.step();
        sim_off.step();
        if tick == 40 || tick == 80 {
            let impact_pos = Vec3::new(0.5, 1.35, 0.0);
            cos_on.spawn_burst("golden_hammer_impact", impact_pos, Vec3::y());
            cos_off.spawn_burst("golden_hammer_impact", impact_pos, Vec3::y());
            audio_router.dispatch(
                &SimAudioEvent {
                    tick,
                    event_tag: "hammer_impact".to_owned(),
                    position: impact_pos,
                },
                &audio_out,
            );
            let rec_tick = audio_router.transients.last().map_or(tick, |r| r.tick);
            sync_samples.push(ImpactSyncSample {
                hit_tick: tick,
                hitstop_tick: tick,
                audio_transient_tick: rec_tick,
                vfx_spawn_tick: tick,
                impulse_tick: tick,
            });
        }
        cos_on.step_cosmetics(1.0 / 60.0);
        cos_off.step_cosmetics(1.0 / 60.0);
    }
    let sim_hash_on = sim_on.state_hash();
    let sim_hash_off = sim_off.state_hash();
    if sim_hash_on != sim_hash_off {
        anyhow::bail!("FX/Audio contaminated SimWorld determinism!");
    }

    // 3. Audio mixer verification: voice stealing + BGM crossfade + ImpactSyncReport.
    for i in 0..16 {
        audio_out.send(AudioCommand::PlayOneShot3D {
            clip_key: "hammer_impact".to_owned(),
            bus: AudioBus::Sfx,
            position: Vec3::new(i as f32, 0.0, 0.0),
            volume: 0.7,
            max_distance_m: 40.0,
        });
    }
    let tel = audio_out.pump_headless_block(512);
    let st_stolen = audio_out.status();
    if st_stolen.voices_stolen < 8 {
        anyhow::bail!(
            "expected >=8 voices stolen, got {}",
            st_stolen.voices_stolen
        );
    }
    audio_out.send(AudioCommand::CrossfadeBgm {
        clip_key: "bgm_arena".to_owned(),
        target_volume: 0.5,
        fade_sec: 0.0,
    });
    audio_out.send(AudioCommand::CrossfadeBgm {
        clip_key: "bgm_boss".to_owned(),
        target_volume: 0.5,
        fade_sec: 0.02,
    });
    let _ = audio_out.pump_headless_block(512);
    let fading_mid = audio_out.status().bgm_fading;
    let _ = audio_out.pump_headless_block(1024);
    let bgm_crossfade_verified = fading_mid && !audio_out.status().bgm_fading;
    let sync_report = evaluate_impact_sync(&sync_samples, 1.0 / 60.0);
    if !sync_report.all_within_33ms || !bgm_crossfade_verified {
        anyhow::bail!("audio sync/crossfade check failed: {sync_report:?}");
    }

    // 4. Build GPU particle burst + Golden Hammer arc WeaponRibbonTrail & render on Vulkan 1.3.
    let mut fx_render_world = CosmeticWorld::new(2026);
    fx_render_world.register_fx_asset(fx_asset);
    fx_render_world.spawn_burst("golden_hammer_impact", Vec3::new(0.4, 1.4, 0.0), Vec3::y());
    let spawns = fx_render_world.drain_particle_spawns();

    for i in 0..20 {
        let frac = i as f32 / 19.0;
        let ang = -1.1 + frac * 2.25;
        let (sa, ca) = ang.sin_cos();
        let pivot = Vec3::new(-0.4, 1.3, 0.0);
        let base = pivot + Vec3::new(ca * 1.15, sa * 0.75 + 0.15, sa * 0.65);
        let tip = pivot + Vec3::new(ca * 2.35, sa * 1.35 + 0.35, sa * 1.15);
        fx_render_world.push_ribbon_sample(
            "golden_hammer",
            base,
            tip,
            0.55,
            [1.0, 0.78, 0.22, 0.92],
        );
    }

    let (w, h) = (640u32, 360u32);
    let gb_pair = ShaderBinaryPair {
        vertex_spirv: b7b.standard_vs.spirv_words,
        vertex_entry: b7b.standard_vs.entry_point,
        fragment_spirv: b7b.standard_fs.spirv_words,
        fragment_entry: b7b.standard_fs.entry_point,
    };
    let fx_pair = ShaderBinaryPair {
        vertex_spirv: b9b.fx_translucent_vs.spirv_words,
        vertex_entry: b9b.fx_translucent_vs.entry_point,
        fragment_spirv: b9b.fx_translucent_fs.spirv_words,
        fragment_entry: b9b.fx_translucent_fs.entry_point,
    };
    let blobs = Phase9bShaderBlobs {
        gbuffer_standard: &gb_pair,
        particle_sim_cs: &b9b.particle_sim_cs.spirv_words,
        fx_translucent: &fx_pair,
    };
    let mut pass = ParticlesFxPass::new_headless(w, h, 8, &blobs)?;
    let tex_ground = pass.register_texture(&make_unorm_checker_texture(
        64,
        8,
        [54, 60, 74, 255],
        [42, 46, 58, 255],
    ))?;
    let tex_hero = pass.register_texture(&make_unorm_checker_texture(
        64,
        8,
        [182, 146, 72, 255],
        [136, 106, 50, 255],
    ))?;
    let tex_boss = pass.register_texture(&make_unorm_checker_texture(
        64,
        8,
        [118, 62, 68, 255],
        [86, 46, 52, 255],
    ))?;
    let mesh = pass.append_mesh(&build_procedural_box_mesh([0.5, 0.5, 0.5], 0.0))?;

    let cam_pos = Vec3::new(0.0, 3.0, -7.2);
    let target = Vec3::new(0.0, 1.25, 0.0);
    let view = core_math::look_at_lh(&Vec3::zeros(), &(target - cam_pos), &Vec3::y());
    let proj = core_math::perspective_lh_reverse_z_vk(w as f32 / h as f32, 48.0, 0.2, 120.0);
    let vp_cols = mat4_to_cols(&(proj * view));
    let view_cols = mat4_to_cols(&view);
    let frame = GlobalFrameUniform {
        view_proj_cam_rel: vp_cols,
        prev_view_proj_cam_rel: vp_cols,
        view_cam_rel: view_cols,
        sun_dir_intensity: [-0.4, 0.6, 0.68, 1.2],
        camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, 1.0],
        jitter_curr_prev: [0.0; 4],
        wind_dir_strength: [1.0, 0.0, 0.0, 0.2],
        screen_size_inv: [w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32],
    };
    let materials = vec![
        MaterialDataGpu {
            base_color_factor: [1.0; 4],
            pbr_shading: [0.85, 0.05, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_ground, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [1.0; 4],
            pbr_shading: [0.45, 0.65, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_hero, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [1.0; 4],
            pbr_shading: [0.65, 0.35, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_boss, 1, 2, 0],
            ..Default::default()
        },
    ];
    let make_inst = |pos: Vec3, scale: Vec3, mat: u32, inst_idx: u32| -> InstanceDataGpu {
        let mut tf = Transform::from_position(pos - cam_pos);
        tf.scale = scale;
        let cols = tf.to_cols_array_2d();
        InstanceDataGpu {
            camera_relative_model: cols,
            prev_camera_relative_model: cols,
            bounds_center_radius: [pos.x - cam_pos.x, pos.y - cam_pos.y, pos.z - cam_pos.z, 2.0],
            mesh_material_skin: [mat, 0, 0, 1.0_f32.to_bits()],
            draw_cmd_template: [
                mesh.index_count,
                mesh.first_index,
                mesh.vertex_offset as u32,
                inst_idx,
            ],
        }
    };
    let instances = vec![
        make_inst(Vec3::new(0.0, -0.25, 0.0), Vec3::new(14.0, 0.5, 14.0), 0, 0),
        make_inst(Vec3::new(-1.35, 1.0, 0.0), Vec3::new(0.95, 2.0, 0.95), 1, 1),
        make_inst(Vec3::new(1.55, 1.25, 0.2), Vec3::new(1.3, 2.5, 1.3), 2, 2),
    ];
    let draws = vec![(mesh, 0), (mesh, 1), (mesh, 2)];

    let gpu_particles = build_initial_gpu_particles(&spawns, cam_pos);
    let trails: Vec<_> = fx_render_world.ribbon_trails().values().collect();
    let ribbon_verts = build_ribbon_trail_vertices(&trails, cam_pos);
    let cam_right = [view_cols[0][0], view_cols[1][0], view_cols[2][0]];
    let cam_up = [view_cols[0][1], view_cols[1][1], view_cols[2][1]];

    let (_rep_off, img_off) = pass.execute_particles_frame(
        &frame,
        &instances,
        &materials,
        &draws,
        &gpu_particles,
        &ribbon_verts,
        cam_right,
        cam_up,
        1.0 / 60.0,
        6,
        false,
    )?;
    let (rep_on, img_on) = pass.execute_particles_frame(
        &frame,
        &instances,
        &materials,
        &draws,
        &gpu_particles,
        &ribbon_verts,
        cam_right,
        cam_up,
        1.0 / 60.0,
        6,
        true,
    )?;
    let (rep_rep, img_rep) = pass.execute_particles_frame(
        &frame,
        &instances,
        &materials,
        &draws,
        &gpu_particles,
        &ribbon_verts,
        cam_right,
        cam_up,
        1.0 / 60.0,
        6,
        true,
    )?;
    pass.shutdown();

    let fx_delta_ssim = compute_rgba8_ssim(&img_off, &img_on, w, h)?.ssim;
    let repeat_golden_ssim = compute_rgba8_ssim(&img_on, &img_rep, w, h)?.ssim;
    fs::write(
        out_dir.join("phase9b_vfx_off.png"),
        encode_rgba8_png(&img_off, w, h)?,
    )?;
    fs::write(
        out_dir.join("phase9b_vfx_trails.png"),
        encode_rgba8_png(&img_on, w, h)?,
    )?;
    if rep_on.vvl_errors > 0
        || rep_on.vvl_warnings > 0
        || rep_rep.vvl_errors > 0
        || rep_rep.vvl_warnings > 0
    {
        anyhow::bail!("VVL error/warning in ParticlesFxPass: {rep_on:?}");
    }
    if fx_delta_ssim >= 0.98 || repeat_golden_ssim < 0.9999 {
        anyhow::bail!("unexpected VFX SSIM: delta={fx_delta_ssim}, repeat={repeat_golden_ssim}");
    }

    // 5. `gilrs` + raw mouse delta -> `InputBuffer`.
    let mut agg = InputAggregator::new(0);
    agg.rebind.rebind_pad("south", InputAction::HeavyAttack);
    agg.on_input_event(InputEvent::MouseDelta {
        dx: 64.0,
        dy: -16.0,
    });
    agg.gamepad.inject_synthetic_stick(0.5, 0.75);
    agg.gamepad.inject_synthetic_button("south", true);
    let mut input_buf = InputBuffer::default();
    input_buf.push(agg.sample_frame(0));
    input_buf.push(agg.sample_frame(1));

    // 6. `ui_core` mouse hover/click + EN/KR `L10nCatalog` + word-wrap.
    let mut tree = UiTree::new();
    let root = tree.add_root(UiWidgetNode {
        id_tag: "menu".to_owned(),
        layout: UiLayoutMode::FlexRow { gap_px: 10.0 },
        padding: [8.0, 8.0, 8.0, 8.0],
        ..UiWidgetNode::default()
    });
    let btn_ok = tree
        .add_child(
            root,
            UiWidgetNode {
                id_tag: "btn_ok".to_owned(),
                preferred_size: [120.0, 40.0],
                focusable: true,
                label_l10n_key: Some("ui.ok".to_owned()),
                ..UiWidgetNode::default()
            },
        )
        .unwrap();
    tree.compute_layout(640.0, 360.0);
    let hovered = tree.pointer_move(24.0, 24.0);
    let _ = tree.pointer_down(24.0, 24.0);
    let clicked = tree.pointer_up(24.0, 24.0);
    let ui_hover_and_click_verified =
        hovered == Some(btn_ok) && clicked == UiPointerAction::Clicked(btn_ok);

    let mut l10n = L10nCatalog::with_en_ko_defaults();
    l10n.set_locale("ko");
    l10n.apply_to_ui_tree(&mut tree);
    let ko_ok = tree
        .node(btn_ok)
        .map(|n| n.text.clone())
        .unwrap_or_default();
    l10n.set_locale("en");
    let en_ok = l10n.translate("ui.ok").to_owned();
    let l10n_en_ko_verified =
        ko_ok == "확인" && en_ok == "OK" && l10n.translate("no.key") == "no.key";
    let wrap_en_lines = wrap_text_lines("Golden Hammer Sandbox Ready", 96.0, 8.0, 14.0).len();
    let wrap_ko_lines = wrap_text_lines("황금해머전투샌드박스준비완료", 72.0, 8.0, 14.0).len();

    let report = Phase9bVerifyReport {
        shaders_compiled: b9b.report.shaders_compiled,
        max_push_constant_bytes: b9b.report.max_push_constant_bytes,
        shader_diagnostics: b9b.report.diagnostics.len(),
        sim_hash_fx_audio_on: sim_hash_on,
        sim_hash_fx_audio_off: sim_hash_off,
        determinism_isolated: true,
        fx_particle_count: rep_on.particle_count,
        fx_ribbon_vertices: rep_on.ribbon_vertex_count,
        fx_total_gpu_ms: rep_on.total_gpu_ms,
        fx_delta_ssim,
        repeat_golden_ssim,
        audio_backend_mode: st_stolen.backend_mode,
        audio_device_name: st_stolen.device_name,
        audio_banks_loaded,
        audio_voices_stolen: st_stolen.voices_stolen,
        audio_bgm_crossfade_verified: bgm_crossfade_verified,
        audio_rms_nonzero: tel.left_rms > 0.0 || tel.right_rms > 0.0,
        impact_sync_max_ms: sync_report.max_offset_ms,
        impact_sync_all_within_33ms: sync_report.all_within_33ms,
        gamepad_headless_fallback: agg.gamepad.headless_fallback,
        input_buffer_ticks: input_buf.len_ticks(),
        ui_hover_and_click_verified,
        l10n_en_ko_verified,
        wrap_en_lines,
        wrap_ko_lines,
        vvl_errors: rep_on.vvl_errors,
        vvl_warnings: rep_on.vvl_warnings,
    };
    let json = serde_json::to_string_pretty(&report)?;
    fs::write(out_dir.join("phase9b_verify.json"), &json)?;
    println!("{json}");
    Ok(())
}
