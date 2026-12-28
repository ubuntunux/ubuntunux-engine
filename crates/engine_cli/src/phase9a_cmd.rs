//! Phase 9-A verification: `50 agents × 20,000 ticks` deterministic twin-run across
//! `TacticalFsm`, `AiProfile`, `PlayPatternTracker`, `NavAgent`, `WeightedSpawnDirector`,
//! `ActionTimeline`, `InputBufferQueue`, `StatModifierStack`, and `CameraRig`.

use anyhow::Result;
use core_ids::EntityId;
use core_math::{Aabb, SeededRng, Vec3};
use schemars::schema_for;
use serde::Serialize;
use sim_kits::action_timeline::{ActionCancelWindow, ActionTimelineDef, ActionTimelineState};
use sim_kits::agent_ai::PlayPatternTracker;
use sim_kits::camera_rig::{CameraLockMode, CameraRigConfig, CameraRigState};
use sim_kits::input_buffer::InputBufferQueue;
use sim_kits::nav_agent::{NavAgentConfig, NavAgentState};
use sim_kits::navigation::NavGrid;
use sim_kits::spatial::HeightField;
use sim_kits::spatial_bvh::{CollisionBvh, LAYER_CAMERA_COLLISION};
use sim_kits::spawn_director::{SpawnDirectorConfig, WeightedSpawnDirector};
use sim_kits::stat_modifier::{ModifierOp, StatModifier, StatModifierStack};
use sim_kits::tactical_ai::{AiProfile, TacticalFsm, TacticalObservation};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
struct Phase9aVerifyReport {
    agents: usize,
    ticks: u32,
    agent_ticks_total: u64,
    twin_hashes_match: bool,
    state_hash_blake3: String,
    fsm_transitions: u64,
    action_cancel_succeeded: bool,
    stat_modifier_expired: bool,
    camera_collision_clamped: bool,
    camera_shake_applied: bool,
    nav_stuck_recoveries_tested: bool,
    spawned_wave_total: usize,
    atlas_tables_json: String,
}

#[derive(Debug, Serialize)]
struct Phase9aAtlasTables {
    ai_profile: AiProfile,
    spawn_config: SpawnDirectorConfig,
    action_defs: Vec<ActionTimelineDef>,
    camera_config: CameraRigConfig,
    schemas: BTreeMap<String, serde_json::Value>,
}

fn build_action_defs() -> BTreeMap<String, ActionTimelineDef> {
    let mut defs = BTreeMap::new();
    defs.insert(
        "slash".to_owned(),
        ActionTimelineDef {
            id: "slash".to_owned(),
            startup_ticks: 4,
            active_ticks: 4,
            recovery_ticks: 8,
            cancel_windows: vec![ActionCancelWindow {
                start_tick: 6,
                end_tick: 12,
                allowed_tags: vec!["dodge".to_owned()],
            }],
            stamina_cost: 12.0,
            cooldown_ticks: 0,
        },
    );
    defs.insert(
        "dodge".to_owned(),
        ActionTimelineDef {
            id: "dodge".to_owned(),
            startup_ticks: 2,
            active_ticks: 6,
            recovery_ticks: 4,
            cancel_windows: Vec::new(),
            stamina_cost: 14.0,
            cooldown_ticks: 4,
        },
    );
    defs
}

#[allow(clippy::type_complexity)]
fn run_swarm_sim(
    agents: usize,
    ticks: u32,
    seed: u64,
) -> (String, u64, bool, bool, bool, bool, bool, usize) {
    let dt = 1.0 / 60.0;
    let hf = HeightField::flat(17, 17, 1.5, 0.0);
    let nav = NavGrid::bake_from_heightfield(&hf, 45.0);
    let flow = nav.compute_flow_field(Vec3::zeros());
    let profile = AiProfile::default_skirmisher();
    let director = WeightedSpawnDirector::new(SpawnDirectorConfig::default_skirmish_pool());
    let action_defs = build_action_defs();
    let mut tracker = PlayPatternTracker::default();
    for i in 0..8 {
        tracker.observe(if i < 6 { "heavy_attack" } else { "dodge" });
    }

    let mut cam_bvh = CollisionBvh::new();
    cam_bvh.insert(
        EntityId::new(1, 1),
        Aabb::new(Vec3::new(-4.0, 0.0, -3.5), Vec3::new(4.0, 4.0, -2.5)),
        LAYER_CAMERA_COLLISION,
    );
    cam_bvh.rebuild_sah();

    let mut rng = SeededRng::from_seed(seed);
    let mut fsms = vec![TacticalFsm::default(); agents];
    let mut nav_agents: Vec<NavAgentState> = (0..agents)
        .map(|i| {
            let a = (i as f32 / agents as f32) * std::f32::consts::TAU;
            let p = Vec3::new(a.cos() * 6.0, 0.0, a.sin() * 6.0);
            NavAgentState::new(p, NavAgentConfig::default())
        })
        .collect();
    // Test A* smoothing once at spawn.
    if let Some(a0) = nav_agents.first_mut() {
        let _ = a0.set_destination(&nav, Vec3::new(4.0, 0.0, 4.0));
    }

    let mut timeline = ActionTimelineState::default();
    let mut buf = InputBufferQueue::new(10);
    let mut stats = StatModifierStack::default();
    stats.set_base("damage", 100.0);
    stats.add_modifier(StatModifier {
        id: "rally_buff".to_owned(),
        stat_key: "damage".to_owned(),
        op: ModifierOp::Mul,
        value: 0.2,
        remaining_ticks: Some(120),
    });
    let mut cam_rig = CameraRigState::new(CameraRigConfig::default());
    cam_rig.set_lock(CameraLockMode::HardLock, Some(Vec3::new(0.0, 1.2, 6.0)));
    cam_rig.add_trauma(0.75);

    let mut cam_clamped = false;
    let mut cam_shaked = false;
    let mut spawned_total = 0usize;
    let active_counts = BTreeMap::new();

    for t in 0..ticks {
        if t % 4000 == 0 {
            let threat = (t as f32 / ticks as f32).clamp(0.0, 1.0);
            spawned_total += director.spawn_wave(threat, &active_counts, &mut rng).len();
        }
        if t == 10 {
            let slash = &action_defs["slash"];
            let _ = timeline.try_start_or_cancel(slash, u64::from(t));
            buf.push("dodge", u64::from(t) + 2, 10);
        }
        let _ = timeline.consume_buffered(&mut buf, &action_defs, u64::from(t));
        let _ = timeline.step_tick();
        stats.step_tick();
        if t < 60 {
            let out = cam_rig.step(
                Vec3::new(0.0, 1.5, 0.0),
                [0.01, 0.0],
                &cam_bvh,
                &mut rng,
                dt,
            );
            cam_clamped |= out.collision_clamped;
            cam_shaked |= out.roll_rad.abs() > 1e-4;
        }
        for i in 0..agents {
            let dist = 2.0 + ((t.wrapping_add(i as u32 * 13)) % 100) as f32 * 0.05;
            let obs = TacticalObservation {
                distance_m: dist,
                self_hp_ratio: 0.3 + ((t.wrapping_add(i as u32 * 7)) % 70) as f32 * 0.01,
                self_stamina_ratio: 0.85,
                target_attacking: t.is_multiple_of(31),
                ally_count_nearby: 2,
            };
            let _ = fsms[i].decide(&profile, &obs, Some(&tracker), &mut rng);
            let nb_idx = (i + 1) % agents;
            let nb_pos = nav_agents[nb_idx].position;
            let _ = nav_agents[i].step_steer(&[nb_pos], Some(&flow), &nav, dt);
        }
    }

    // Explicitly verify stuck-detection recovery on a dedicated probe agent.
    let mut probe = NavAgentState::new(Vec3::new(-4.0, 0.0, -4.0), NavAgentConfig::default());
    let _ = probe.set_destination(&nav, Vec3::new(4.0, 0.0, 4.0));
    let freeze = probe.position;
    for _ in 0..24 {
        probe.position = freeze;
        let _ = probe.step_steer(&[], None, &nav, dt);
    }

    let mut hasher = blake3::Hasher::new();
    let mut total_trans = 0u64;
    for (f, a) in fsms.iter().zip(nav_agents.iter()) {
        hasher.update(&(f.state as u8).to_le_bytes());
        hasher.update(&f.transitions.to_le_bytes());
        total_trans += u64::from(f.transitions);
        for v in [a.position.x, a.position.y, a.position.z] {
            let norm = if v == 0.0 { 0.0_f32 } else { v };
            hasher.update(&norm.to_le_bytes());
        }
    }
    hasher.update(&timeline.cancel_count.to_le_bytes());
    hasher.update(&stats.expired_count.to_le_bytes());
    (
        hasher.finalize().to_hex().to_string(),
        total_trans,
        timeline.cancel_count >= 1,
        stats.expired_count >= 1,
        cam_clamped,
        cam_shaked,
        probe.recovery_count >= 1,
        spawned_total,
    )
}

pub fn run_phase9a_verify(out_dir: PathBuf) -> Result<()> {
    fs::create_dir_all(&out_dir)?;
    let (agents, ticks) = (50usize, 20_000u32);
    let (ha, trans, cancel_ok, mod_exp, cam_clamp, cam_shake, stuck_ok, spawned) =
        run_swarm_sim(agents, ticks, 20_261_229);
    let (hb, ..) = run_swarm_sim(agents, ticks, 20_261_229);
    let twin_ok = ha == hb;

    let mut schemas = BTreeMap::new();
    schemas.insert(
        "AiProfile".to_owned(),
        serde_json::to_value(schema_for!(AiProfile))?,
    );
    schemas.insert(
        "SpawnDirectorConfig".to_owned(),
        serde_json::to_value(schema_for!(SpawnDirectorConfig))?,
    );
    schemas.insert(
        "ActionTimelineDef".to_owned(),
        serde_json::to_value(schema_for!(ActionTimelineDef))?,
    );
    schemas.insert(
        "CameraRigConfig".to_owned(),
        serde_json::to_value(schema_for!(CameraRigConfig))?,
    );
    let atlas = Phase9aAtlasTables {
        ai_profile: AiProfile::default_skirmisher(),
        spawn_config: SpawnDirectorConfig::default_skirmish_pool(),
        action_defs: build_action_defs().into_values().collect(),
        camera_config: CameraRigConfig::default(),
        schemas,
    };
    let atlas_path = out_dir.join("phase9a_atlas_tables.json");
    fs::write(&atlas_path, serde_json::to_vec_pretty(&atlas)?)?;

    if !twin_ok || !cancel_ok || !mod_exp || !cam_clamp || !cam_shake || !stuck_ok || spawned == 0 {
        anyhow::bail!(
            "Phase 9-A failed: twin={twin_ok}, cancel={cancel_ok}, mod_exp={mod_exp}, \
             cam=({cam_clamp},{cam_shake}), stuck={stuck_ok}, spawned={spawned}"
        );
    }

    let report = Phase9aVerifyReport {
        agents,
        ticks,
        agent_ticks_total: agents as u64 * u64::from(ticks),
        twin_hashes_match: twin_ok,
        state_hash_blake3: ha,
        fsm_transitions: trans,
        action_cancel_succeeded: cancel_ok,
        stat_modifier_expired: mod_exp,
        camera_collision_clamped: cam_clamp,
        camera_shake_applied: cam_shake,
        nav_stuck_recoveries_tested: stuck_ok,
        spawned_wave_total: spawned,
        atlas_tables_json: atlas_path.display().to_string(),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
