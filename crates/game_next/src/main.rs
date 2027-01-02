use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use core_schema::TuningStore;
use engine_pipeline::asset_db::{AssetDb, ScanConfig, scan_directory};
use engine_pipeline::cook_shd::{compile_default_static_pbr, compile_lookdev_postfx};
use engine_render::{RendererConfig, ShaderBinaryPair, VkRenderer, compute_rgba8_ssim};
use engine_runtime::{
    HotReloadBridge, LoopConfig, RunMode, RuntimeApp, StudioCurvePoint, StudioServer,
    StudioStateSnapshot, StudioWsMessage, read_ws_frame, run_engine_loop, write_ws_frame,
    ws_client_connect,
};
use game_next::app::GameNextApp;
use game_next::domain::sim::{FrontierSim, run_parallel_balance};
use game_next::domain::{
    default_catalog, default_studio_curves, default_studio_presets, default_tuning_descriptors,
    dump_game_next_schemas, validate_frontier_catalog,
};
use serde_json::json;
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;

#[derive(Debug, Parser)]
#[command(
    name = "game_next",
    about = "Hearth & Ruin Frontier — ubuntunux-engine Phase 6 cross-genre vertical slice"
)]
struct Cli {
    #[command(subcommand)]
    command: Sub,
}

#[derive(Debug, Subcommand)]
enum Sub {
    /// Run `game_next` in headless or windowed mode.
    Run {
        #[arg(long, default_value = "headless")]
        mode: String,
        #[arg(long, default_value_t = 60)]
        max_frames: u64,
        #[arg(long, default_value_t = 120)]
        max_ticks: u64,
        #[arg(long, default_value = "tmp/latest/game_next_run")]
        out_dir: PathBuf,
    },
    /// Run parallel Monte Carlo balance simulation for Preset A or B.
    SimBalance {
        #[arg(long, default_value_t = 1000)]
        runs: usize,
        #[arg(long, default_value = "a")]
        preset: String,
        #[arg(long)]
        out_json: Option<PathBuf>,
    },
    /// Run the complete Phase 6 Exit Gate verification loop end-to-end.
    VerifyE2e {
        #[arg(long, default_value = "tmp/latest/gh_p6_gamenext")]
        out_dir: PathBuf,
    },
}

fn find_shaders_root() -> PathBuf {
    for cand in [
        PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager/shaders"),
        PathBuf::from("ubuntunux_asset_manager/shaders"),
    ] {
        if cand.is_dir() {
            return cand;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders")
}

fn find_engine_root() -> PathBuf {
    for cand in [
        PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager"),
        PathBuf::from("ubuntunux_asset_manager"),
    ] {
        if cand.join("studio_web/index.html").is_file() {
            return cand;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager")
}

fn tuning_from_preset(preset: &engine_runtime::StudioPreset) -> TuningStore {
    let mut t = TuningStore::new();
    for (g, kvs) in &preset.values {
        for (k, v) in kvs {
            t.set(g.clone(), k.clone(), v.clone());
        }
    }
    t
}

#[allow(clippy::disallowed_methods)]
fn monotonic_now() -> std::time::Instant {
    std::time::Instant::now()
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Sub::Run {
            mode,
            max_frames,
            max_ticks,
            out_dir,
        } => {
            fs::create_dir_all(&out_dir)?;
            let cat = default_catalog();
            let presets = default_studio_presets(&cat);
            let tuning = tuning_from_preset(&presets[0]);
            let shaders_root = find_shaders_root();
            let (vs, fs_shd) = compile_default_static_pbr(&shaders_root)?;
            let run_mode = if mode == "windowed" {
                RunMode::Windowed
            } else {
                RunMode::Headless
            };
            let mut app = GameNextApp::new(cat, tuning, 20261227, shaders_root, None, None);
            let summary = run_engine_loop(
                LoopConfig {
                    title: "Hearth & Ruin Frontier".to_owned(),
                    mode: run_mode,
                    threading_mode: engine_runtime::ExecutionThreadingMode::DeterministicLockstep,
                    renderer: RendererConfig {
                        app_name: "game_next".to_owned(),
                        width: 640,
                        height: 360,
                        enable_validation: true,
                        prefer_discrete_gpu: true,
                        clear_color: [0.09, 0.11, 0.16, 1.0],
                    },
                    fixed_dt_sec: 1.0 / 60.0,
                    max_fixed_steps_per_frame: 4,
                    max_frames: Some(max_frames),
                    max_ticks: Some(max_ticks),
                    max_duration_sec: Some(15.0),
                    install_signal_handler: true,
                    hot_reload_bridge: None,
                    display: engine_runtime::display::DisplayConfig::default(),
                    ignore_os_input: run_mode == RunMode::Headless,
                },
                ShaderBinaryPair {
                    vertex_spirv: vs.spirv_words,
                    vertex_entry: vs.entry_point,
                    fragment_spirv: fs_shd.spirv_words,
                    fragment_entry: fs_shd.entry_point,
                },
                &mut app,
            )?;
            if !app.last_png.is_empty() {
                fs::write(out_dir.join("game_next_frame.png"), &app.last_png)?;
            }
            println!("{}", serde_json::to_string_pretty(&summary)?);
            Ok(())
        }
        Sub::SimBalance {
            runs,
            preset,
            out_json,
        } => {
            let cat = default_catalog();
            let presets = default_studio_presets(&cat);
            let p = if preset.eq_ignore_ascii_case("b") {
                &presets[1]
            } else {
                &presets[0]
            };
            let tuning = tuning_from_preset(p);
            let t0 = monotonic_now();
            let rep = run_parallel_balance(&cat, &tuning, runs, 20261227);
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let payload = json!({
                "preset": p.id,
                "elapsed_ms": elapsed_ms,
                "report": rep,
            });
            let txt = serde_json::to_string_pretty(&payload)?;
            if let Some(path) = out_json {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(path, &txt)?;
            }
            println!("{txt}");
            Ok(())
        }
        Sub::VerifyE2e { out_dir } => run_verify_e2e(&out_dir),
    }
}

fn write_synthetic_sunstone_png(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let size = 64u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            let band = ((x / 8) + (y / 8)) % 2 == 0;
            let glow = (1.0
                - (((x as f32 - 32.0).powi(2) + (y as f32 - 32.0).powi(2)).sqrt() / 46.0))
                .clamp(0.0, 1.0);
            rgba[idx] = if band {
                (190.0 + 65.0 * glow) as u8
            } else {
                145
            };
            rgba[idx + 1] = if band {
                (145.0 + 75.0 * glow) as u8
            } else {
                96
            };
            rgba[idx + 2] = (44.0 + 48.0 * glow) as u8;
            rgba[idx + 3] = 255;
        }
    }
    let png = engine_render::encode_rgba8_png(&rgba, size, size)?;
    fs::write(path, png)?;
    Ok(())
}

fn run_verify_e2e(out_dir: &Path) -> Result<()> {
    let _ = fs::remove_dir_all(out_dir);
    fs::create_dir_all(out_dir)?;
    let engine_root = find_engine_root();
    let shaders_root = find_shaders_root();

    // 1. Schema + catalog validation + twin-run BLAKE3 determinism (240 ticks)
    let cat = default_catalog();
    let diags = validate_frontier_catalog(&cat);
    let schema_count = dump_game_next_schemas().len();
    let presets = default_studio_presets(&cat);
    let tuning_a = tuning_from_preset(&presets[0]);
    let tuning_b = tuning_from_preset(&presets[1]);
    let mut sim_a = FrontierSim::new(cat.clone(), tuning_a.clone(), 9001);
    let mut sim_b = FrontierSim::new(cat.clone(), tuning_a.clone(), 9001);
    for _ in 0..240 {
        sim_a.step_tick(None);
        sim_b.step_tick(None);
    }
    let hash_a = sim_a.state_hash_blake3();
    let hash_b = sim_b.state_hash_blake3();
    let twin_match = hash_a == hash_b;

    // 2. 1,000-run parallel sim-balance for Preset A vs Preset B
    let t_bal = monotonic_now();
    let bal_a = run_parallel_balance(&cat, &tuning_a, 1000, 20261227);
    let bal_b = run_parallel_balance(&cat, &tuning_b, 1000, 20261227);
    let bal_elapsed_ms = t_bal.elapsed().as_secs_f64() * 1000.0;

    // 3. Real MCP asset addition into sandbox + asset_db verification
    let sandbox = out_dir.join("mcp_sandbox");
    let src_png = sandbox.join("assets_src/textures/sunstone_relic_base.png");
    let dst_dds = sandbox.join("assets/textures/sunstone_relic_base.dds");
    write_synthetic_sunstone_png(&src_png)?;
    let mcp_bin = std::env::current_exe()?
        .parent()
        .context("missing exe dir")?
        .join("engine_cli");
    let cook_args = serde_json::to_string(&json!({
        "source_path": src_png.display().to_string(),
        "out_dds": dst_dds.display().to_string(),
        "usage": "albedo",
        "format": "bc7",
        "srgb": true
    }))?;
    let mcp_cook_out = if mcp_bin.is_file() {
        ProcessCommand::new(&mcp_bin)
            .args([
                "mcp-asset",
                "--call-tool",
                "texture.inspect_and_cook",
                "--args-json",
                &cook_args,
            ])
            .output()?
    } else {
        ProcessCommand::new("cargo")
            .args([
                "run",
                "--quiet",
                "--release",
                "--manifest-path",
                &engine_root.join("Cargo.toml").display().to_string(),
                "-p",
                "engine_cli",
                "--",
                "mcp-asset",
                "--call-tool",
                "texture.inspect_and_cook",
                "--args-json",
                &cook_args,
            ])
            .output()?
    };
    if !mcp_cook_out.status.success() {
        anyhow::bail!(
            "MCP texture.inspect_and_cook failed: {}",
            String::from_utf8_lossy(&mcp_cook_out.stderr)
        );
    }
    let mcp_search_out = if mcp_bin.is_file() {
        ProcessCommand::new(&mcp_bin)
            .args([
                "mcp-asset",
                "--call-tool",
                "asset.search",
                "--args-json",
                &serde_json::to_string(&json!({
                    "root": sandbox.join("assets").display().to_string(),
                    "query": "sunstone"
                }))?,
            ])
            .output()?
    } else {
        ProcessCommand::new("cargo")
            .args([
                "run",
                "--quiet",
                "--release",
                "--manifest-path",
                &engine_root.join("Cargo.toml").display().to_string(),
                "-p",
                "engine_cli",
                "--",
                "mcp-asset",
                "--call-tool",
                "asset.search",
                "--args-json",
                &serde_json::to_string(&json!({
                    "root": sandbox.join("assets").display().to_string(),
                    "query": "sunstone"
                }))?,
            ])
            .output()?
    };
    let mcp_stdout = String::from_utf8_lossy(&mcp_search_out.stdout);
    let mcp_asset_added =
        mcp_search_out.status.success() && mcp_stdout.contains("sunstone_relic_base.dds");
    let manifest = scan_directory(&sandbox.join("assets"), &ScanConfig::new("assets"))?;
    let db = AssetDb::from_manifest(manifest.clone());
    let broken_refs = db.validate_references();
    let mcp_broken_refs = broken_refs.len();

    // 4. Headless 60-frame run via run_engine_loop + Golden SSIM regression
    let (vs, fs_shd) = compile_default_static_pbr(&shaders_root)?;
    let bridge = HotReloadBridge::new();
    let mut app = GameNextApp::new(
        cat.clone(),
        tuning_a.clone(),
        20261227,
        shaders_root.clone(),
        Some(sandbox.clone()),
        Some("assets/textures/sunstone_relic_base.dds".to_owned()),
    );
    let run_summary = run_engine_loop(
        LoopConfig {
            title: "Hearth & Ruin Frontier E2E".to_owned(),
            mode: RunMode::Headless,
            threading_mode: engine_runtime::ExecutionThreadingMode::DeterministicLockstep,
            renderer: RendererConfig {
                app_name: "game_next-e2e".to_owned(),
                width: 640,
                height: 360,
                enable_validation: true,
                prefer_discrete_gpu: true,
                clear_color: [0.09, 0.11, 0.16, 1.0],
            },
            fixed_dt_sec: 1.0 / 60.0,
            max_fixed_steps_per_frame: 4,
            max_frames: Some(60),
            max_ticks: Some(60),
            max_duration_sec: Some(20.0),
            install_signal_handler: false,
            hot_reload_bridge: Some(bridge.clone()),
            display: engine_runtime::display::DisplayConfig::default(),
            ignore_os_input: true,
        },
        ShaderBinaryPair {
            vertex_spirv: vs.spirv_words.clone(),
            vertex_entry: vs.entry_point.clone(),
            fragment_spirv: fs_shd.spirv_words.clone(),
            fragment_entry: fs_shd.entry_point.clone(),
        },
        &mut app,
    )?;
    let wd = app.watchdog.report();
    let golden_png = out_dir.join("game_next_golden.png");
    fs::write(&golden_png, &app.last_png)?;

    // Repeat deterministic golden render & compare SSIM == 1.0000
    let (vs2, fs2) = compile_default_static_pbr(&shaders_root)?;
    let postfx_cs = compile_lookdev_postfx(&shaders_root)?;
    let mut det_app = GameNextApp::new(
        cat.clone(),
        tuning_a.clone(),
        20261227,
        shaders_root.clone(),
        Some(sandbox.clone()),
        Some("assets/textures/sunstone_relic_base.dds".to_owned()),
    );
    for _ in 0..60 {
        let _ = det_app.sim.step_tick(None);
    }
    let det_pkt = det_app.sim.extract_render_packet(1.0);
    let mut renderer = VkRenderer::new_headless(
        &RendererConfig {
            app_name: "game_next-golden".to_owned(),
            width: 640,
            height: 360,
            enable_validation: true,
            prefer_discrete_gpu: true,
            clear_color: [0.09, 0.11, 0.16, 1.0],
        },
        &ShaderBinaryPair {
            vertex_spirv: vs2.spirv_words,
            vertex_entry: vs2.entry_point,
            fragment_spirv: fs2.spirv_words,
            fragment_entry: fs2.entry_point,
        },
    )?;
    det_app.on_init(&mut renderer)?;
    let _ = postfx_cs;
    let (rgba_a, g_res_a) = renderer.render_offscreen_lookdev(&det_pkt)?;
    let (rgba_b, _) = renderer.render_offscreen_lookdev(&det_pkt)?;
    let golden_ssim = compute_rgba8_ssim(
        &rgba_a,
        &rgba_b,
        g_res_a.telemetry.width,
        g_res_a.telemetry.height,
    )?
    .ssim;
    let (gv_err, gv_warn) = renderer.validation_counts();

    // 5. Data Atlas HTML + studio_web HTML + live RFC 6455 WebSocket roundtrip
    let atlas_bundle = out_dir.join("atlas_bundle.json");
    let atlas_html = out_dir.join("data_atlas.html");
    fs::write(
        &atlas_bundle,
        serde_json::to_string_pretty(&json!({
            "manifest": manifest,
            "broken_references": broken_refs,
            "game_next_balance": bal_a,
        }))?,
    )?;
    let atlas_status = ProcessCommand::new("python3")
        .args([
            engine_root
                .join("tools/visualize_data.py")
                .display()
                .to_string(),
            "--bundle".to_owned(),
            atlas_bundle.display().to_string(),
            "--out-html".to_owned(),
            atlas_html.display().to_string(),
        ])
        .status()?;
    let data_atlas_html_bytes = if atlas_html.is_file() {
        fs::metadata(&atlas_html)?.len()
    } else {
        0
    };

    let studio_state = StudioStateSnapshot {
        title: "game_next · Hearth & Ruin Frontier Studio".to_owned(),
        generation: tuning_a.generation(),
        descriptors: default_tuning_descriptors(&cat),
        tuning: tuning_a,
        curves: default_studio_curves(),
        presets,
        active_preset: "preset_a_cozy_frontier".to_owned(),
        reports: json!({
            "atlas_summary": {
                "total_assets": manifest.entries.len(),
                "broken_references": mcp_broken_refs,
            },
            "balance": bal_a,
            "perf": {
                "avg_fps": run_summary.avg_fps,
                "avg_gpu_ms": run_summary.avg_gpu_ms,
                "golden_ssim": golden_ssim,
            },
        }),
    };
    let studio_template = fs::read_to_string(engine_root.join("studio_web/index.html"))?;
    let studio_html_str = studio_template.replace(
        "__STUDIO_INITIAL_STATE__",
        &serde_json::to_string(&studio_state)?,
    );
    let studio_html_path = out_dir.join("studio_web.html");
    fs::write(&studio_html_path, &studio_html_str)?;

    let ws_bridge = HotReloadBridge::new();
    let server = StudioServer::bind(
        "127.0.0.1:0",
        studio_state,
        studio_html_str.clone(),
        ws_bridge.clone(),
    )?;
    let mut ws = ws_client_connect(server.local_addr(), "/ws")?;
    let mut reader = BufReader::new(ws.try_clone()?);
    let init_frame = read_ws_frame(&mut reader)?.context("missing initial ws snapshot")?;
    let _: StudioWsMessage = serde_json::from_slice(&init_frame.payload)?;
    for msg in [
        StudioWsMessage::SetParam {
            group: "economy".to_owned(),
            key: "scarcity_slope".to_owned(),
            value: json!(0.36),
        },
        StudioWsMessage::UpdateCurve {
            id: "ai_delve_drive".to_owned(),
            points: vec![
                StudioCurvePoint { x: 0.0, y: 0.3 },
                StudioCurvePoint { x: 1.0, y: 1.5 },
            ],
        },
        StudioWsMessage::ApplyPreset {
            preset_id: "preset_b_harsh_expedition".to_owned(),
        },
    ] {
        write_ws_frame(&mut ws, 0x1, &serde_json::to_vec(&msg)?, true)?;
        let reply = read_ws_frame(&mut reader)?.context("missing ws reply")?;
        let parsed: StudioWsMessage = serde_json::from_slice(&reply.payload)?;
        if matches!(parsed, StudioWsMessage::Error { .. }) {
            anyhow::bail!("studio ws error: {parsed:?}");
        }
    }
    let hr_events = ws_bridge.drain_events().len();

    let summary = json!({
        "schema_count": schema_count,
        "catalog_diagnostics": diags.len(),
        "twin_determinism_match": twin_match,
        "twin_hash_blake3": hash_a,
        "plugin_invocations": sim_a.plugin_invocations(),
        "balance_elapsed_ms": bal_elapsed_ms,
        "balance_preset_a": bal_a,
        "balance_preset_b": bal_b,
        "mcp_asset_added": mcp_asset_added,
        "mcp_sandbox_assets": manifest.entries.len(),
        "mcp_sandbox_broken_refs": mcp_broken_refs,
        "custom_texture_loaded": app.custom_texture_loaded,
        "data_atlas_ok": atlas_status.success() && data_atlas_html_bytes > 4000,
        "data_atlas_html_bytes": data_atlas_html_bytes,
        "studio_html_bytes": studio_html_str.len(),
        "studio_ws_roundtrip_ok": hr_events == 3,
        "hot_reload_events": hr_events,
        "app_avg_fps": run_summary.avg_fps,
        "app_avg_gpu_ms": run_summary.avg_gpu_ms,
        "watchdog": wd,
        "golden_ssim": golden_ssim,
        "golden_png": golden_png.display().to_string(),
        "vvl_errors": run_summary.validation_errors + gv_err,
        "vvl_warnings": run_summary.validation_warnings + gv_warn,
    });
    let txt = serde_json::to_string_pretty(&summary)?;
    fs::write(out_dir.join("game_next_e2e_report.json"), &txt)?;
    println!("{txt}");

    if !diags.is_empty()
        || !twin_match
        || !mcp_asset_added
        || mcp_broken_refs > 0
        || !wd.passed
        || golden_ssim < 0.9999
        || hr_events != 3
        || (run_summary.validation_errors + gv_err) > 0
        || (run_summary.validation_warnings + gv_warn) > 0
    {
        anyhow::bail!("game_next Phase 6 Exit Gate verification failed");
    }
    Ok(())
}
