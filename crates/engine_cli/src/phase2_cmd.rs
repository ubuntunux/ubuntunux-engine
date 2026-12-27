use anyhow::Result;
use core_math::Transform;
use core_schema::EngineCommand;
use rayon::prelude::*;
use serde::Serialize;
use sim_kits::agent_ai::{FastNpcAgent, hash_npc_batch, step_npc_batch_deterministic};
use sim_world::{InputFrame, LinearVelocity, ReplayBundle, SimConfig, SimWorld, replay_and_diff};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
struct SimBalanceReport {
    runs: usize,
    seed: u64,
    elapsed_ms: f64,
    win_rate: f64,
    avg_ttk_ticks: f64,
    avg_resource_depletion_tick: f64,
}

#[derive(Debug, Serialize)]
struct NpcSoakReport {
    npcs: usize,
    ticks: u32,
    elapsed_ms: f64,
    ticks_per_sec: f64,
    parallel_hash_blake3: String,
    sequential_hash_blake3: Option<String>,
    determinism_verified: bool,
}

#[allow(clippy::disallowed_methods)]
fn now() -> std::time::Instant {
    std::time::Instant::now()
}

pub fn run_sim_balance(runs: usize, seed: u64, out_json: Option<PathBuf>) -> Result<()> {
    let n = runs.max(1);
    let t0 = now();
    let results: Vec<(bool, u32, u32)> = (0..n)
        .into_par_iter()
        .map(|i| {
            let mut s = seed.wrapping_add(i as u64 * 7919);
            let mut rand_f32 = || -> f32 {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((s >> 40) as f32) / ((1u32 << 24) as f32)
            };
            let mut p_hp = 150.0_f32;
            let mut e_hp = 140.0_f32;
            let mut p_stam = 100.0_f32;
            let mut depleted_tick = 0u32;
            let mut tick = 0u32;
            while p_hp > 0.0 && e_hp > 0.0 && tick < 600 {
                tick += 1;
                if tick.is_multiple_of(22) {
                    p_stam = (p_stam - 18.0).max(0.0);
                    if p_stam <= 1.0 && depleted_tick == 0 {
                        depleted_tick = tick;
                    }
                    let dmg = 18.0 + rand_f32() * 14.0;
                    e_hp -= dmg;
                } else {
                    p_stam = (p_stam + 1.2).min(100.0);
                }
                if tick.is_multiple_of(28) {
                    p_hp -= 12.0 + rand_f32() * 16.0;
                }
            }
            (
                e_hp <= 0.0,
                tick,
                if depleted_tick == 0 {
                    tick
                } else {
                    depleted_tick
                },
            )
        })
        .collect();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let wins = results.iter().filter(|r| r.0).count();
    let avg_ttk = results.iter().map(|r| f64::from(r.1)).sum::<f64>() / n as f64;
    let avg_dep = results.iter().map(|r| f64::from(r.2)).sum::<f64>() / n as f64;

    let report = SimBalanceReport {
        runs: n,
        seed,
        elapsed_ms,
        win_rate: wins as f64 / n as f64,
        avg_ttk_ticks: avg_ttk,
        avg_resource_depletion_tick: avg_dep,
    };
    let json = serde_json::to_string_pretty(&report)?;
    if let Some(p) = out_json {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&p, &json)?;
    }
    println!("{json}");
    Ok(())
}

pub fn run_npc_soak(npcs: usize, ticks: u32, seed: u64, verify_determinism: bool) -> Result<()> {
    let mut par: Vec<FastNpcAgent> = (0..npcs as u32)
        .map(|id| FastNpcAgent::from_seed(id, seed))
        .collect();
    let t0 = now();
    for t in 0..u64::from(ticks) {
        step_npc_batch_deterministic(&mut par, t, 1.0 / 60.0, true);
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let par_hash = hash_npc_batch(&par);

    let (seq_hash, verified) = if verify_determinism {
        let mut seq: Vec<FastNpcAgent> = (0..npcs as u32)
            .map(|id| FastNpcAgent::from_seed(id, seed))
            .collect();
        for t in 0..u64::from(ticks) {
            step_npc_batch_deterministic(&mut seq, t, 1.0 / 60.0, false);
        }
        let sh = hash_npc_batch(&seq);
        let ok = sh == par_hash;
        if !ok {
            anyhow::bail!("NPC soak determinism mismatch: par={par_hash} seq={sh}");
        }
        (Some(sh), ok)
    } else {
        (None, false)
    };

    let report = NpcSoakReport {
        npcs,
        ticks,
        elapsed_ms,
        ticks_per_sec: if elapsed_ms > 0.0 {
            f64::from(ticks) / (elapsed_ms / 1000.0)
        } else {
            0.0
        },
        parallel_hash_blake3: par_hash,
        sequential_hash_blake3: seq_hash,
        determinism_verified: verified,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

pub fn run_replay_debug(
    start_tick: u64,
    end_tick: u64,
    inject_bug_tick: u64,
    out_json: Option<PathBuf>,
) -> Result<()> {
    let mut world = SimWorld::new(SimConfig {
        seed: 999,
        fixed_dt_sec: 1.0 / 60.0,
    });
    let actor = world.spawn_actor("probe_actor", None, Transform::IDENTITY);
    world.insert_component(
        actor,
        LinearVelocity {
            linear: core_math::Vec3::new(1.0, 0.0, 0.0),
            yaw_rate_rad_per_sec: 0.0,
        },
    );
    let initial = world.snapshot();
    let inputs: Vec<InputFrame> = (0..=end_tick)
        .map(|t| InputFrame {
            tick: t,
            player_id: 0,
            ..InputFrame::default()
        })
        .collect();
    let bundle = ReplayBundle {
        label: "intentional_velocity_spike_repro".to_owned(),
        initial_snapshot: initial,
        input_frames: inputs,
        total_ticks: end_tick,
    };

    let diffs = replay_and_diff(
        &mut world,
        &bundle,
        start_tick,
        end_tick,
        Some(actor),
        |w, t, _frames| {
            if t == inject_bug_tick {
                let _ = w.apply_command(
                    0,
                    &EngineCommand::PatchComponent {
                        entity: actor,
                        component: "linear_velocity".to_owned(),
                        patch: serde_json::json!({ "linear": [99.0, 0.0, 0.0] }),
                    },
                );
            }
            w.step();
        },
    );
    let bug_isolated = diffs
        .iter()
        .any(|d| d.tick == inject_bug_tick + 1 && d.component == "linear_velocity");
    let report = serde_json::json!({
        "bundle_label": bundle.label,
        "start_tick": start_tick,
        "end_tick": end_tick,
        "inject_bug_tick": inject_bug_tick,
        "bug_isolated_exact_tick": bug_isolated,
        "diff_count": diffs.len(),
        "diffs": diffs,
    });
    let json = serde_json::to_string_pretty(&report)?;
    if let Some(p) = out_json {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&p, &json)?;
    }
    println!("{json}");
    Ok(())
}
