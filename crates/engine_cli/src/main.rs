mod asset_db_cmd;
mod asset_layers_cmd;
mod atlas_cmd;
mod cli;
mod cook_cmd;
mod filmstrip_cmd;
mod fixtures;
mod ingest_cmd;
mod mcp_asset;
mod offscreen;
mod phase2_cmd;
mod phase3_cmd;
mod phase5_cmd;
mod phase7a_cmd;
mod phase7b_cmd;
mod phase7c_cmd;
mod phase7d_cmd;
mod phase7e_cmd;
mod phase7e_scene;
mod phase7f_cmd;
mod phase7f_scene;
mod phase8a_cmd;
mod phase8b_cmd;
mod phase8c_cmd;
mod phase9a_cmd;
mod phase9b_cmd;
mod phase9c_cmd;
mod studio_cmd;

use anyhow::{Context, Result};
use clap::Parser;
use cli::{Cli, Command};
use core_ids::AssetGuid;
use core_math::{Aabb, Transform, Vec3};
use core_schema::{EngineCommand, RenderFramePacket, dump_all_schemas};
use serde::Serialize;
use sim_world::{LinearVelocity, RenderMeshBinding, SimConfig, SimWorld};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
struct DumpSchemasManifest {
    out_dir: String,
    written_files: Vec<String>,
}

#[derive(Debug, Serialize)]
struct HeadlessSimReport {
    seed: u64,
    actors: usize,
    ticks: u32,
    elapsed_ms: f64,
    ticks_per_sec: f64,
    state_hash_blake3: String,
    determinism_verified: bool,
    snapshot_restore_verified: bool,
    dry_run_isolation_verified: bool,
    opaque_draw_count: usize,
    transparent_draw_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_packet: Option<RenderFramePacket>,
}

#[allow(clippy::disallowed_methods)]
fn monotonic_now() -> std::time::Instant {
    std::time::Instant::now()
}

fn build_world(seed: u64, actors: usize, commands: &[EngineCommand]) -> Result<SimWorld> {
    let mut world = SimWorld::new(SimConfig {
        seed,
        fixed_dt_sec: 1.0 / 60.0,
    });
    let mesh_guid = AssetGuid::from_logical_path("meshes/props/rock.gltf");
    let mat_guid = AssetGuid::from_logical_path("materials/props/rock.matinst");

    for i in 0..actors {
        let pos = Vec3::new(
            world.rng_mut().range_f32(-100.0, 100.0),
            world.rng_mut().range_f32(0.0, 10.0),
            world.rng_mut().range_f32(-100.0, 100.0),
        );
        let vel = Vec3::new(
            world.rng_mut().range_f32(-3.0, 3.0),
            0.0,
            world.rng_mut().range_f32(-3.0, 3.0),
        );
        let yaw_rate = world.rng_mut().range_f32(-1.5, 1.5);
        let entity = world.spawn_actor(
            format!("actor_{i:04}"),
            Some(mesh_guid),
            Transform::from_position(pos),
        );
        world.insert_component(
            entity,
            LinearVelocity {
                linear: vel,
                yaw_rate_rad_per_sec: yaw_rate,
            },
        );
        world.insert_component(
            entity,
            RenderMeshBinding {
                mesh: mesh_guid,
                material: mat_guid,
                local_aabb: Aabb::UNIT,
                transparent: i % 8 == 0,
            },
        );
    }

    if !commands.is_empty() {
        let receipts = world.apply_commands(commands);
        for receipt in receipts {
            if !receipt.applied {
                anyhow::bail!(
                    "command {} failed: {:?}",
                    receipt.command_index,
                    receipt.diagnostics
                );
            }
        }
    }
    Ok(world)
}

fn encode_json<T: Serialize>(value: &T, pretty: bool) -> Result<String> {
    if pretty {
        Ok(serde_json::to_string_pretty(value)?)
    } else {
        Ok(serde_json::to_string(value)?)
    }
}

fn run_dump_schemas(out_dir: Option<PathBuf>, pretty: bool) -> Result<()> {
    let schemas = dump_all_schemas();
    if let Some(dir) = out_dir {
        fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create output directory {}", dir.display()))?;
        let mut written_files = Vec::with_capacity(schemas.len());
        for (name, schema) in &schemas {
            let file_path = dir.join(format!("{name}.schema.json"));
            let json = encode_json(schema, pretty)?;
            fs::write(&file_path, format!("{json}\n"))
                .with_context(|| format!("failed to write {}", file_path.display()))?;
            written_files.push(file_path.display().to_string());
        }
        let manifest = DumpSchemasManifest {
            out_dir: dir.display().to_string(),
            written_files,
        };
        println!("{}", encode_json(&manifest, true)?);
    } else {
        println!("{}", encode_json(&schemas, pretty)?);
    }
    Ok(())
}

fn run_headless_sim(
    seed: u64,
    actors: usize,
    ticks: u32,
    commands_file: Option<PathBuf>,
    verify_determinism: bool,
    dump_frame_packet: bool,
) -> Result<()> {
    let commands: Vec<EngineCommand> = if let Some(path) = commands_file {
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read commands file {}", path.display()))?;
        serde_json::from_str(&raw).with_context(|| {
            format!(
                "failed to parse EngineCommand array from {}",
                path.display()
            )
        })?
    } else {
        Vec::new()
    };

    let mut world = build_world(seed, actors, &commands)?;
    let start = monotonic_now();
    world.step_n(ticks);
    let elapsed_sec = start.elapsed().as_secs_f64();
    let hash_a = world.state_hash();

    let mut determinism_verified = false;
    let mut snapshot_restore_verified = false;
    let mut dry_run_isolation_verified = false;

    if verify_determinism {
        // 1. Twin run parity check.
        let mut twin = build_world(seed, actors, &commands)?;
        twin.step_n(ticks);
        let hash_b = twin.state_hash();
        if hash_a != hash_b {
            anyhow::bail!("determinism mismatch: primary={hash_a} twin={hash_b}");
        }
        determinism_verified = true;

        // 2. Snapshot + mutate + 1-click restore check.
        let snap = twin.snapshot();
        let probe_id = twin.spawn_actor("rollback_probe", None, Transform::IDENTITY);
        let _ = twin.despawn(probe_id);
        twin.step_n(60);
        twin.restore(&snap);
        if twin.state_hash() != hash_a {
            anyhow::bail!(
                "snapshot restore mismatch: expected={hash_a} restored={}",
                twin.state_hash()
            );
        }
        snapshot_restore_verified = true;

        // 3. Dry-run isolation check.
        let dry_cmds = vec![EngineCommand::SpawnActor {
            name: "dry_run_actor".to_owned(),
            archetype: None,
            transform: Transform::IDENTITY,
        }];
        let report = twin.dry_run(&dry_cmds, 30);
        if twin.state_hash() != hash_a || report.pre_hash != hash_a || report.post_hash == hash_a {
            anyhow::bail!("dry-run isolation check failed");
        }
        dry_run_isolation_verified = true;
    }

    let packet = world.extract_render_packet(0.5);
    let opaque_draw_count = packet.opaque_draws.len();
    let transparent_draw_count = packet.transparent_draws.len();
    let ticks_per_sec = if elapsed_sec > 0.0 {
        (ticks as f64) / elapsed_sec
    } else {
        0.0
    };

    let report = HeadlessSimReport {
        seed,
        actors,
        ticks,
        elapsed_ms: elapsed_sec * 1000.0,
        ticks_per_sec,
        state_hash_blake3: hash_a,
        determinism_verified,
        snapshot_restore_verified,
        dry_run_isolation_verified,
        opaque_draw_count,
        transparent_draw_count,
        frame_packet: dump_frame_packet.then_some(packet),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::DumpSchemas { out_dir, pretty } => run_dump_schemas(out_dir, pretty),
        Command::HeadlessSim {
            seed,
            actors,
            ticks,
            commands_file,
            verify_determinism,
            dump_frame_packet,
        } => run_headless_sim(
            seed,
            actors,
            ticks,
            commands_file,
            verify_determinism,
            dump_frame_packet,
        ),
        Command::InspectFixtures { resources_dir } => {
            let report = fixtures::inspect_fixtures(&resources_dir)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Command::AssetDb { action } => asset_db_cmd::run_asset_db(action),
        Command::AssetLayers {
            project_root,
            prefixes,
            resolve_paths,
            out_json,
            strict,
        } => asset_layers_cmd::run_asset_layers(
            project_root,
            prefixes,
            resolve_paths,
            out_json,
            strict,
        ),
        Command::CookTex {
            source,
            out_dds,
            usage,
            format,
            srgb,
            orm_pack,
        } => cook_cmd::run_cook_tex(source, out_dds, &usage, &format, srgb, orm_pack),
        Command::CookAudio { bank_spec, out_dir } => cook_cmd::run_cook_audio(bank_spec, out_dir),
        Command::McpAsset {
            call_tool,
            args_json,
        } => mcp_asset::run_mcp_asset(call_tool, args_json),
        Command::Atlas {
            project_root,
            out_html,
            bundle_json,
            filmstrip_png,
            filmstrip_json,
            catalog_file,
            sim_balance_json,
            fun_proxy_json,
            serve,
            port,
        } => atlas_cmd::run_atlas(
            project_root,
            out_html,
            bundle_json,
            filmstrip_png,
            filmstrip_json,
            catalog_file,
            sim_balance_json,
            fun_proxy_json,
            serve,
            port,
        ),
        Command::SimBalance {
            runs,
            seed,
            out_json,
        } => phase2_cmd::run_sim_balance(runs, seed, out_json),
        Command::NpcSoak {
            npcs,
            ticks,
            seed,
            verify_determinism,
        } => phase2_cmd::run_npc_soak(npcs, ticks, seed, verify_determinism),
        Command::ReplayDebug {
            start_tick,
            end_tick,
            inject_bug_tick,
            out_json,
        } => phase2_cmd::run_replay_debug(start_tick, end_tick, inject_bug_tick, out_json),
        Command::CaptureFilmstrip {
            out_png,
            out_json,
            aov,
            tile_width,
            tile_height,
        } => filmstrip_cmd::run_capture_filmstrip(out_png, out_json, &aov, tile_width, tile_height),
        Command::CheckShaders { shaders_dir } => offscreen::run_check_shaders(shaders_dir),
        Command::CookShd {
            source,
            suite_dir,
            out_spv,
            out_reflect,
            out_dir,
            stage,
            entry_point,
        } => {
            if let Some(dir) = suite_dir {
                let dst = out_dir.context("--out-dir is required with --suite-dir")?;
                let arts = engine_pipeline::cook_shd::cook_shader_suite_to_dir(&dir, &dst)?;
                println!("{}", serde_json::to_string_pretty(&arts)?);
                Ok(())
            } else {
                let src = source.context("pass either --source or --suite-dir")?;
                let spv = out_spv.context("--out-spv is required with --source")?;
                let refl = out_reflect.context("--out-reflect is required with --source")?;
                let st = match stage.as_deref() {
                    Some("vertex") | Some("vert") => {
                        Some(engine_pipeline::cook_shd::ShaderStage::Vertex)
                    }
                    Some("fragment") | Some("frag") => {
                        Some(engine_pipeline::cook_shd::ShaderStage::Fragment)
                    }
                    Some("compute") | Some("comp") => {
                        Some(engine_pipeline::cook_shd::ShaderStage::Compute)
                    }
                    Some(other) => anyhow::bail!("unsupported stage '{other}'"),
                    None => None,
                };
                let art = engine_pipeline::cook_shd::cook_shader_to_disk(
                    &src,
                    st,
                    entry_point.as_deref(),
                    &[],
                    &spv,
                    &refl,
                )?;
                println!("{}", serde_json::to_string_pretty(&art)?);
                Ok(())
            }
        }
        Command::Phase3Bench {
            resources_dir,
            shaders_dir,
            width,
            height,
            out_dir,
        } => phase3_cmd::run_phase3_bench(resources_dir, shaders_dir, width, height, out_dir),
        Command::IngestRaw {
            input,
            out_gltf,
            target_height_m,
            max_triangles,
            out_sheet_png,
            out_json,
            skip_blender,
        } => ingest_cmd::run_ingest_raw(ingest_cmd::IngestRawArgs {
            input,
            out_gltf,
            target_height_m,
            max_triangles,
            out_sheet_png,
            out_json,
            skip_blender,
        }),
        Command::LivelinkTest => ingest_cmd::run_livelink_test(),
        Command::Phase5Verify {
            assets_root,
            out_dir,
        } => phase5_cmd::run_phase5_verify(assets_root, out_dir),
        Command::Phase7aVerify {
            shaders_dir,
            out_dir,
        } => phase7a_cmd::run_phase7a_verify(shaders_dir, out_dir),
        Command::Phase7bVerify {
            shaders_dir,
            out_dir,
        } => phase7b_cmd::run_phase7b_verify(shaders_dir, out_dir),
        Command::Phase7cVerify {
            shaders_dir,
            out_dir,
        } => phase7c_cmd::run_phase7c_verify(shaders_dir, out_dir),
        Command::Phase7dVerify {
            shaders_dir,
            out_dir,
        } => phase7d_cmd::run_phase7d_verify(shaders_dir, out_dir),
        Command::Phase7eVerify {
            shaders_dir,
            out_dir,
        } => phase7e_cmd::run_phase7e_verify(shaders_dir, out_dir),
        Command::Phase7fVerify {
            project_root,
            scene_path,
            shaders_dir,
            out_dir,
        } => phase7f_cmd::run_phase7f_verify(project_root, scene_path, shaders_dir, out_dir),
        Command::Phase8aVerify { out_dir } => phase8a_cmd::run_phase8a_verify(out_dir),
        Command::Phase8bVerify { out_dir } => phase8b_cmd::run_phase8b_verify(out_dir),
        Command::Phase8cVerify { out_dir } => phase8c_cmd::run_phase8c_verify(out_dir),
        Command::Phase9aVerify { out_dir } => phase9a_cmd::run_phase9a_verify(out_dir),
        Command::Phase9bVerify { out_dir } => phase9b_cmd::run_phase9b_verify(out_dir),
        Command::Phase9cVerify { out_dir } => phase9c_cmd::run_phase9c_verify(out_dir),
        Command::Studio {
            project_root,
            out_html,
            balance_json,
            perf_json,
            serve,
            port,
            self_test,
        } => studio_cmd::run_studio_cmd(
            project_root,
            out_html,
            balance_json,
            perf_json,
            serve,
            port,
            self_test,
        ),
        Command::OffscreenShot {
            mesh,
            texture,
            resources_dir,
            shaders_dir,
            out_png,
            out_telemetry,
            out_bboxes,
            width,
            height,
            ticks,
            no_validation,
        } => offscreen::run_offscreen_shot(offscreen::OffscreenShotArgs {
            mesh,
            texture,
            resources_dir,
            shaders_dir,
            out_png,
            out_telemetry,
            out_bboxes,
            width,
            height,
            ticks,
            no_validation,
        }),
    }
}
