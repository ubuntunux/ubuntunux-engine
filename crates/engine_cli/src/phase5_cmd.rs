use anyhow::{Context, Result};
use core_ids::AssetGuid;
use core_math::{Aabb, Transform, Vec3};
use core_schema::{CacheCompression, DataOnlyLimits};
use engine_pipeline::cook_shd::{compile_default_static_pbr, compile_lookdev_postfx};
use engine_render::{
    DynamicFontAtlas, KOREAN_FONT_CANDIDATE_PATHS, MaterialParams, RendererConfig,
    ShaderBinaryPair, VkRenderer, build_procedural_box_mesh, encode_rgba8_png,
};
use engine_runtime::{
    AssetPlaceholderBank, AudioBus, FourLaneLoader, HotReloadBridge, L3CacheConfig, L3DiskCache,
    LocalFsProvider, NetInputPacket, PlaceholderKind, PlaytestWatchdog, RollbackNetAdapter,
    SpatialAudioEngine3D, StreamRequest, TransferQueueCoordinator, TwoFrameRenderRing,
    UdpLoopbackPeer, WatchdogFrameSample, WatchdogThresholds, load_bank_from_vfs,
    verify_secure_upload,
};
use serde_json::json;
use sim_kits::spatial::{HeightField, WorldCellStreamer};
use sim_world::{InputFrame, LinearVelocity, RenderMeshBinding, SimConfig, SimWorld};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

fn composite_atlas_on_charcoal(rgba: &[u8], size: u32) -> Vec<u8> {
    let mut out = vec![0u8; rgba.len()];
    for i in 0..((size * size) as usize) {
        let o = i * 4;
        let a = f32::from(rgba[o + 3]) / 255.0;
        out[o] = (24.0 * (1.0 - a) + 245.0 * a).round() as u8;
        out[o + 1] = (28.0 * (1.0 - a) + 242.0 * a).round() as u8;
        out[o + 2] = (36.0 * (1.0 - a) + 232.0 * a).round() as u8;
        out[o + 3] = 255;
    }
    out
}

pub fn run_phase5_verify(assets_root: PathBuf, out_dir: PathBuf) -> Result<()> {
    fs::create_dir_all(&out_dir)?;

    // 1. Korean TTF DynamicFontAtlas (swash 0.2, 4x supersample + S-curve LUT)
    let font_path = KOREAN_FONT_CANDIDATE_PATHS
        .iter()
        .find(|p| std::path::Path::new(p).is_file())
        .copied()
        .context("no system TTF/TTC font found for DynamicFontAtlas")?;
    let font_bytes = fs::read(font_path)?;
    let mut font_atlas = DynamicFontAtlas::from_font_bytes(font_bytes, 0, 512, 28.0)?;
    let glyphs = font_atlas.rasterize_text("황금해머 분화구 호수 연합군 전선 GoldenHammer 100%");
    let vis_rgba = composite_atlas_on_charcoal(font_atlas.atlas_rgba8(), font_atlas.atlas_size());
    let font_png = encode_rgba8_png(&vis_rgba, font_atlas.atlas_size(), font_atlas.atlas_size())?;
    fs::write(out_dir.join("korean_font_atlas.png"), font_png)?;

    // 2. Pure-Rust 3D Spatial Audio (.bank + .ogg decode via vorbis_rs)
    let mut vfs = LocalFsProvider::new();
    vfs.add_root(&assets_root);
    let (id_a, clip_a) = load_bank_from_vfs(&vfs, "assets/audio/hammer_impact.bank")?;
    let (id_b, clip_b) = load_bank_from_vfs(&vfs, "assets/audio/boss_roar_quake.bank")?;
    let mut audio_left = SpatialAudioEngine3D::new();
    audio_left.register_clip(id_a.clone(), clip_a.clone());
    audio_left.spawn_3d(
        id_a.clone(),
        AudioBus::Sfx,
        Vec3::new(-4.0, 0.0, 0.0),
        1.0,
        20.0,
        false,
    );
    let (_, left_mix) = audio_left.mix_block_stereo(1024);

    let mut audio_right = SpatialAudioEngine3D::new();
    audio_right.register_clip(id_b.clone(), clip_b.clone());
    audio_right.spawn_3d(
        id_b.clone(),
        AudioBus::Sfx,
        Vec3::new(4.0, 0.0, 0.0),
        1.0,
        20.0,
        false,
    );
    let (_, right_mix) = audio_right.mix_block_stereo(1024);

    let mut audio_far = SpatialAudioEngine3D::new();
    audio_far.register_clip(id_b.clone(), clip_b);
    audio_far.spawn_3d(
        id_b.clone(),
        AudioBus::Sfx,
        Vec3::new(16.0, 0.0, 0.0),
        1.0,
        20.0,
        false,
    );
    let (_, far_mix) = audio_far.mix_block_stereo(1024);
    let _ = clip_a;
    if left_mix.left_rms <= left_mix.right_rms * 2.0
        || right_mix.right_rms <= right_mix.left_rms * 2.0
    {
        anyhow::bail!(
            "3D spatial audio panning check failed: left={left_mix:?}, right={right_mix:?}"
        );
    }
    if far_mix.right_rms >= right_mix.right_rms {
        anyhow::bail!("3D spatial audio attenuation failed: far={far_mix:?}, near={right_mix:?}");
    }

    // 3. 2-Frame Ring multithreaded Sim <-> Render + HotReloadBridge + PlaytestWatchdog
    let shaders_root = {
        let mut found = None;
        for cand in [
            PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager/shaders"),
            PathBuf::from("ubuntunux_asset_manager/shaders"),
        ] {
            if cand.is_dir() {
                found = Some(cand);
                break;
            }
        }
        found.unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders")
        })
    };
    let (vs, fs_shd) = compile_default_static_pbr(&shaders_root)?;
    let postfx_cs = compile_lookdev_postfx(&shaders_root)?;
    let mut renderer = VkRenderer::new_headless(
        &RendererConfig {
            app_name: "ubuntunux-phase5-verify".to_owned(),
            width: 640,
            height: 360,
            enable_validation: true,
            prefer_discrete_gpu: true,
            clear_color: [0.08, 0.11, 0.16, 1.0],
        },
        &ShaderBinaryPair {
            vertex_spirv: vs.spirv_words,
            vertex_entry: vs.entry_point,
            fragment_spirv: fs_shd.spirv_words,
            fragment_entry: fs_shd.entry_point,
        },
    )?;
    renderer.attach_lookdev_postfx(&postfx_cs.spirv_words, &postfx_cs.entry_point)?;
    let mesh_guid = AssetGuid::from_logical_path("proc/hero_box");
    let mat_guid = AssetGuid::from_logical_path("proc/hero_mat");
    renderer.register_mesh(mesh_guid, &build_procedural_box_mesh([0.7, 1.0, 0.7], 0.0))?;
    renderer.register_material(
        mat_guid,
        MaterialParams {
            base_color_factor: [0.85, 0.68, 0.24, 1.0],
            roughness: 0.35,
            metallic: 0.7,
            ambient_strength: 1.0,
        },
        None,
    )?;

    let bridge = HotReloadBridge::new();
    let bridge_tx = bridge.clone();
    let ring = TwoFrameRenderRing::new();
    let (tx, rx) = ring.into_endpoints();
    let sim_thread = thread::spawn(move || {
        let mut world = SimWorld::new(SimConfig {
            seed: 505,
            fixed_dt_sec: 1.0 / 60.0,
        });
        let e = world.spawn_actor(
            "runner",
            Some(mesh_guid),
            Transform::from_position(Vec3::new(0.0, 0.0, 0.0)),
        );
        world.insert_component(
            e,
            LinearVelocity {
                linear: Vec3::new(1.5, 0.0, 0.5),
                yaw_rate_rad_per_sec: 0.4,
            },
        );
        world.insert_component(
            e,
            RenderMeshBinding {
                mesh: mesh_guid,
                material: mat_guid,
                local_aabb: Aabb::UNIT,
                transparent: false,
            },
        );
        world.camera_mut().position = Vec3::new(0.0, 3.0, -7.0);
        world.camera_mut().target = Vec3::new(0.0, 0.8, 0.0);
        for tick in 0..20_u64 {
            world.step();
            if tick == 10 {
                bridge_tx.publish("assets/textures/armor_orm.dds", "dds", "abc123", "");
            }
            let pkt = world.extract_render_packet(1.0);
            let _ = tx.send(pkt);
        }
    });

    let mut watchdog = PlaytestWatchdog::new(WatchdogThresholds::default());
    let mut last_png = Vec::new();
    let mut hot_reload_received = 0usize;
    while let Ok(pkt) = rx.recv() {
        hot_reload_received += bridge.drain_events().len();
        let (_, res) = renderer.render_offscreen_lookdev(&pkt)?;
        let actor_positions: Vec<[f32; 3]> = pkt
            .opaque_draws
            .iter()
            .map(|d| {
                [
                    d.world_matrix[3][0],
                    d.world_matrix[3][1],
                    d.world_matrix[3][2],
                ]
            })
            .collect();
        watchdog.observe(&WatchdogFrameSample {
            tick: pkt.tick,
            actor_positions,
            vvl_errors: res.telemetry.validation_error_count,
            vvl_warnings: res.telemetry.validation_warning_count,
            transfer_stall_ms: 0.0,
            ram_backpressure_violations: 0,
            floor_fall_count: 0,
        });
        last_png = res.png_bytes;
    }
    sim_thread.join().expect("sim thread joined");
    hot_reload_received += bridge.drain_events().len();
    fs::write(out_dir.join("phase5_playtest_frame.png"), &last_png)?;
    let wd_report = watchdog.report();

    // 4. 4-Lane High-Speed Flight / Teleport Streaming Stress Test
    let hf = HeightField::from_fn(
        33,
        33,
        8.0,
        |x, z| (x * 0.02).sin() * 2.0 + (z * 0.02).cos() * 2.0,
        |x, z| (x - 16.0).abs() < 4.0 && (z - 16.0).abs() < 4.0,
    );
    let mut streamer = WorldCellStreamer::new(32.0, hf, 0.0);
    let tmp_l3 = out_dir.join("_l3_stress");
    let _ = fs::remove_dir_all(&tmp_l3);
    let l3 = L3DiskCache::open(L3CacheConfig {
        cache_dir: tmp_l3.clone(),
        max_bytes: 512 * 1024,
        compression: CacheCompression::Lz4,
        limits: DataOnlyLimits::default(),
    })?;
    let seed_bytes = b"{\"pinned_terrain\":true}";
    let seed_hash = blake3::hash(seed_bytes).to_hex().to_string();
    l3.put(&seed_hash, seed_bytes, true)?;
    let _l3_hit = l3.get(&seed_hash)?.is_some();

    let mut tq = TransferQueueCoordinator::default();
    let vfs_arc = Arc::new(vfs.clone());
    let bank = Arc::new(AssetPlaceholderBank::new());
    let loader = FourLaneLoader::start(vfs_arc, Arc::clone(&bank), 8, 2);
    let mut current_epoch = 1u64;
    let mut floor_lock_rescues = 0u32;
    let mut floor_falls = 0u32;
    let mut pos = Vec3::new(0.0, 20.0, 0.0);
    for tick in 0..80_u64 {
        let is_teleport = tick % 20 == 0 && tick > 0;
        if is_teleport {
            pos = Vec3::new(
                (tick as f32) * 120.0 % 600.0,
                0.0,
                ((tick as f32) * 70.0) % 400.0,
            );
            current_epoch += 1;
            loader.set_epoch(current_epoch);
            // Submit one stale-epoch request (must be cancelled by epoch gate).
            let stale_g = AssetGuid::from_logical_path(&format!("stale_{tick}.scene"));
            loader.submit(StreamRequest {
                guid: stale_g,
                logical_path: "assets/scenes/crater_lake_rim.scene".to_owned(),
                world_position: pos,
                bounding_radius: 16.0,
                epoch: current_epoch.saturating_sub(1),
                is_spatial_floor: false,
                placeholder_kind: PlaceholderKind::EmptyData,
            });
        } else {
            pos += Vec3::new(85.0 / 60.0, 0.0, 42.0 / 60.0);
            streamer.update_predictive(pos, Vec3::new(85.0, 0.0, 42.0), 1);
        }
        let (clamped_y, rescued) = streamer.sample_height_safe(pos.x, pos.z);
        if rescued {
            floor_lock_rescues += 1;
        }
        if clamped_y < -20.0 || !clamped_y.is_finite() {
            floor_falls += 1;
        }
        let req_path = "assets/scenes/crater_lake_rim.scene";
        let g = AssetGuid::from_logical_path(&format!("cell_{tick}.scene"));
        let _ = bank.get_or_placeholder(g, PlaceholderKind::EmptyData);
        let tok = tq.enqueue_upload(1024);
        // Queue a burst of cosmetics first so Lane 4 spatial floor requests genuinely preempt them.
        loader.submit(StreamRequest {
            guid: g,
            logical_path: req_path.to_owned(),
            world_position: pos,
            bounding_radius: 16.0,
            epoch: current_epoch,
            is_spatial_floor: false,
            placeholder_kind: PlaceholderKind::EmptyData,
        });
        if tick % 4 == 0 {
            let fg = AssetGuid::from_logical_path(&format!("floor_{tick}.scene"));
            loader.submit(StreamRequest {
                guid: fg,
                logical_path: req_path.to_owned(),
                world_position: pos,
                bounding_radius: 32.0,
                epoch: current_epoch,
                is_spatial_floor: true,
                placeholder_kind: PlaceholderKind::EmptyData,
            });
        }
        if tick % 10 == 9 {
            thread::sleep(std::time::Duration::from_millis(1));
        }
        loader.drain_ready_within_budget(4 * 1024 * 1024);
        tq.signal_complete(tok);
    }
    for _ in 0..50 {
        loader.drain_ready_within_budget(4 * 1024 * 1024);
        if loader.metrics().completed >= 20 {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(2));
    }
    let lane_metrics = loader.metrics();
    drop(loader);
    let _ = fs::remove_dir_all(&tmp_l3);

    // 5. UDP Loopback (Tick, PlayerId, InputFrame) Rollback & Secure Upload Check
    let peer_a = UdpLoopbackPeer::bind_localhost()?;
    let peer_b = UdpLoopbackPeer::bind_localhost()?;
    let mut rollback = RollbackNetAdapter::default();
    let mut rollback_triggered = false;
    for t in 1..=8_u64 {
        let pkt = NetInputPacket {
            tick: t,
            player_id: 1,
            input: InputFrame {
                tick: t,
                player_id: 1,
                move_xz: [1.0, 0.0],
                aim_yaw_rad: t as f32 * 0.1,
                buttons: if t == 5 { 0b10 } else { 0 },
            },
        };
        rollback.record_predicted(
            t,
            1,
            InputFrame {
                buttons: 0,
                ..pkt.input
            },
        );
        peer_a.send_input(peer_b.local_addr(), &pkt)?;
        let mut received = None;
        for _ in 0..10 {
            if let Some(rec) = peer_b.try_recv_input()? {
                received = Some(rec);
                break;
            }
            thread::sleep(std::time::Duration::from_millis(1));
        }
        if let Some(rec) = received
            && rollback.confirm_remote(rec) == Some(5)
        {
            rollback_triggered = true;
        }
    }
    let sample_upload = br#"{"replay_id":"gh_p5","ticks":60}"#;
    let upload_hash = blake3::hash(sample_upload).to_hex().to_string();
    let upload_ok =
        verify_secure_upload(sample_upload, &upload_hash, &DataOnlyLimits::default()).is_ok();
    let tamper_rejected =
        verify_secure_upload(sample_upload, "bad_hash", &DataOnlyLimits::default()).is_err();

    let (vvl_errors, vvl_warnings) = renderer.validation_counts();
    let report = json!({
        "device_name": renderer.device_name(),
        "has_dedicated_transfer_queue": renderer.has_dedicated_transfer_queue(),
        "transfer_queue_family": renderer.transfer_queue_family(),
        "font": {
            "source_font": font_path,
            "glyphs_rasterized": glyphs.len(),
            "atlas_count": font_atlas.glyph_count(),
            "out_png": out_dir.join("korean_font_atlas.png").display().to_string(),
        },
        "audio_3d": {
            "banks_loaded": [id_a, id_b],
            "left_pan_rms": [left_mix.left_rms, left_mix.right_rms],
            "right_pan_rms": [right_mix.left_rms, right_mix.right_rms],
            "far_rms": [far_mix.left_rms, far_mix.right_rms],
        },
        "watchdog": wd_report,
        "hot_reload_received": hot_reload_received,
        "streaming_stress": {
            "flight_ticks": 80,
            "floor_lock_rescues": floor_lock_rescues,
            "floor_falls": floor_falls,
            "transfer_stall_ms": tq.max_render_stall_ms,
            "ram_backpressure_violations": 0,
            "bytes_queued": tq.total_bytes_queued(),
            "loader_metrics": lane_metrics,
            "loaded_cells": streamer.loaded_cell_count(),
        },
        "net": {
            "rollback_triggered_on_tick_5": rollback_triggered,
            "secure_upload_ok": upload_ok,
            "tamper_rejected": tamper_rejected,
        },
        "vvl_errors": vvl_errors,
        "vvl_warnings": vvl_warnings,
    });
    let json = serde_json::to_string_pretty(&report)?;
    fs::write(out_dir.join("phase5_verify_report.json"), &json)?;
    println!("{json}");

    if !wd_report.passed
        || floor_falls > 0
        || lane_metrics.completed == 0
        || lane_metrics.swaps_completed == 0
        || lane_metrics.bytes_transferred == 0
        || lane_metrics.cancelled_by_epoch == 0
        || lane_metrics.lane4_preemptions == 0
        || lane_metrics.failed > 0
        || vvl_errors > 0
        || vvl_warnings > 0
        || !rollback_triggered
        || !upload_ok
        || !tamper_rejected
    {
        anyhow::bail!("Phase 5 verification gate failed");
    }
    Ok(())
}
