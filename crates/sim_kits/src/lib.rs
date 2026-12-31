//! Layer 1 pure-CPU gameplay kits (`sim_kits`): GPU/window/audio/FS/OS-clock 0%.
//! Modules: `spatial`, `physics` (`rapier3d 0.36`), `navigation`, `motor`,
//! `agent_ai` (6 subsystems), `scenario_coop`, and `playtest_eval`.

pub mod action_timeline;
pub mod agent_ai;
pub mod anim;
pub mod camera_rig;
pub mod hit_query;
pub mod input_buffer;
pub mod l10n;
pub mod motor;
pub mod motor_kinematic;
pub mod nav_agent;
pub mod navigation;
pub mod physics;
pub mod playtest_eval;
pub mod scenario_coop;
pub mod spatial;
pub mod spatial_bvh;
pub mod spawn_director;
pub mod stat_modifier;
pub mod tactical_ai;
pub mod ui_core;
pub mod ui_widgets;

#[cfg(test)]
mod tests {
    use super::agent_ai::*;
    use super::motor::*;
    use super::navigation::*;
    use super::physics::*;
    use super::playtest_eval::*;
    use super::scenario_coop::*;
    use super::spatial::*;
    use core_ids::EntityId;
    use core_math::{Aabb, Vec3};
    use sim_world::BehaviorRegistry;
    use std::collections::BTreeMap;

    #[test]
    fn spatial_hole_mask_and_floor_safety_lock_prevent_falls() {
        let hf = HeightField::from_fn(
            17,
            17,
            1.0,
            |x, z| (x * 0.1).sin() + (z * 0.1).cos(),
            |x, z| (x - 0.0).abs() < 1.1 && (z - 0.0).abs() < 1.1,
        );
        assert!(hf.sample_height(0.0, 0.0).is_none());
        assert!(hf.sample_height(4.0, 4.0).is_some());

        let mut streamer = WorldCellStreamer::new(16.0, hf, 0.0);
        // Teleport before loading cell -> floor safety lock engages.
        let (y_safe, locked) = streamer.sample_height_safe(200.0, 200.0);
        assert!(locked);
        assert_eq!(y_safe, 0.0);
        assert_eq!(streamer.safety_lock_triggers, 1);

        let loaded =
            streamer.update_predictive(Vec3::new(4.0, 0.0, 4.0), Vec3::new(5.0, 0.0, 0.0), 1);
        assert!(loaded > 0);
        let (_, locked_after) = streamer.sample_height_safe(4.0, 4.0);
        assert!(!locked_after);

        let rel = ChunkCoord::camera_relative_f32(
            ChunkCoord {
                x: 1000,
                y: 0,
                z: -1000,
            },
            LocalOffset {
                x: 3.5,
                y: 1.0,
                z: 2.0,
            },
            ChunkCoord {
                x: 1000,
                y: 0,
                z: -1000,
            },
            LocalOffset {
                x: 0.25,
                y: 0.5,
                z: -1.0,
            },
        );
        assert!((rel.x - 3.25).abs() < 1e-4 && (rel.z - 3.0).abs() < 1e-4);
    }

    #[test]
    fn rapier3d_heightfield_ragdoll_and_hitbox_rewind_work() {
        let hf = HeightField::flat(17, 17, 1.0, 0.0);
        let mut phys = PhysicsWorld::default();
        phys.set_heightfield(&hf);

        let item = EntityId::new(0, 1);
        phys.add_dynamic_sphere(
            item,
            Vec3::new(0.0, 3.0, 0.0),
            0.3,
            Vec3::new(8.0, 0.0, 0.0),
        );
        let corpse = EntityId::new(1, 1);
        phys.spawn_ragdoll(corpse, Vec3::new(2.0, 0.0, 0.0), Vec3::new(12.0, 2.0, 0.0));

        for t in 0..30u64 {
            phys.step(1.0 / 60.0);
            phys.record_hitbox_snapshot(
                t,
                vec![BoneCapsuleHitbox {
                    entity: corpse,
                    bone_name: "head".to_owned(),
                    start: Vec3::new(t as f32 * 0.1, 1.5, 0.0),
                    end: Vec3::new(t as f32 * 0.1, 1.9, 0.0),
                    radius: 0.35,
                }],
            );
        }
        assert!(phys.entity_position(item).unwrap().y >= -0.5);
        assert!(
            phys.raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, -1.0, 0.0), 20.0)
                .is_some()
        );
        let hit = phys.raycast_hitbox_at_tick(
            10,
            Vec3::new(1.0, 1.7, -3.0),
            Vec3::new(0.0, 0.0, 1.0),
            10.0,
        );
        assert!(hit.is_some());
        assert_eq!(hit.unwrap().1, "head");
    }

    #[test]
    fn navgrid_astar_island_detector_and_motor_6dof_spring_arm() {
        let hf = HeightField::flat(11, 11, 1.0, 0.0);
        let mut nav = NavGrid::bake_from_heightfield(&hf, 45.0);
        for x in 0..11 {
            nav.set_blocked(x, 5, true);
        }
        assert!(!nav.detect_islands().is_empty());
        nav.set_blocked(5, 5, false);
        assert!(
            nav.find_path(Vec3::new(-4.0, 0.0, -4.0), Vec3::new(4.0, 0.0, 4.0))
                .is_some()
        );
        let ff = nav.compute_flow_field(Vec3::new(0.0, 0.0, 0.0));
        assert!(ff.contains(&0));

        // 6-DoF pitch past ±90° with zero gimbal lock / NaN.
        let mut plane = SixDoFState::default();
        for _ in 0..120 {
            plane.integrate_attitude(1.2, 0.2, 0.8, 1.0 / 60.0);
            plane.step_flight(0.8, 0.02, 1.0 / 60.0);
        }
        assert!(plane.position.magnitude().is_finite());

        // Spring-arm camera collision sweep.
        let mut bvh = CollisionBvh::new();
        bvh.insert(
            EntityId::new(9, 1),
            Aabb::new(Vec3::new(-2.0, 0.0, -3.0), Vec3::new(2.0, 4.0, -2.0)),
            LAYER_CAMERA_COLLISION,
        );
        let rig = SpringArmCamera::default();
        let cam_pos =
            rig.resolve_position(Vec3::new(0.0, 1.5, 0.0), Vec3::new(0.0, 0.0, -1.0), &bvh);
        assert!(cam_pos.z > -2.5);

        let mut reg = BehaviorRegistry::default();
        reg.set_strategy("locomotion", "hero", "ground");
        let mut motor = CharacterMotorState {
            grounded: true,
            ..CharacterMotorState::default()
        };
        motor.step_with_registry("hero", &reg, [1.0, 0.0], true, &hf, 1.0 / 60.0);
        assert!(motor.velocity.y > 0.0);
    }

    #[test]
    fn agent_ai_subsystems_ltp_volition_self_monitor_and_parallel_determinism() {
        let base = AgentDna::default();
        let dna = base.merge_with_base(&AgentDnaPatch {
            attachment: Some(0.8),
            autonomy: Some(0.7),
            ..AgentDnaPatch::default()
        });
        let mut graph = NeuralMemoryGraph::default();
        graph.reinforce_stimulus("betrayal", AffectDrive::Distress, 0.9, true);
        graph.reinforce_stimulus("noise", AffectDrive::Safety, 0.05, false);
        assert_eq!(graph.sleep_prune(0.1), 1);
        assert!(
            graph
                .stim_edges
                .contains_key(&("betrayal".to_owned(), AffectDrive::Distress))
        );

        let mut mon = SelfMonitor::default();
        mon.begin_episode(
            "heal",
            AffectDrive::Survival,
            InteroceptiveSnapshot {
                distress: 0.8,
                ..Default::default()
            },
            0.3,
        );
        let err = mon.finish_episode(
            InteroceptiveSnapshot {
                distress: 0.1,
                ..Default::default()
            },
            0.5,
            &mut graph,
        );
        assert!(err.unwrap() > 0.0);

        let mut recent = RecentRefusalState::default();
        let eval = VolitionEvaluator::evaluate(
            &VolitionRequest {
                option_tag: 1,
                affects: AffectVector::default(),
                dna,
                bond: 0.2,
                trust: 0.2,
                fatigue: 0.85,
                in_danger: true,
                upset: 0.8,
            },
            &mut recent,
        );
        assert!(eval.outcome.is_refused());
        assert_eq!(recent.repeat_count_for(1), 1);

        let mut tracker = PlayPatternTracker::default();
        tracker.observe("dodge");
        tracker.observe("dodge");
        tracker.observe("guard");
        assert_eq!(tracker.dominant_habit().unwrap().0, "dodge");

        let mut somatic = SomaticState::default();
        assert!(somatic.try_show_bubble(BubbleKind::RequestQuestion, 2.0));
        assert!(!somatic.try_show_bubble(BubbleKind::RequestQuestion, 2.0));

        // Scenario & Coop handover.
        let mut slot = CoopActionSlot::new("shield_boost", 2);
        assert_eq!(
            slot.join("lead", EntityId::new(0, 1), 2),
            CoopPhase::WaitingForPartner
        );
        assert_eq!(
            slot.join("ally", EntityId::new(1, 1), 2),
            CoopPhase::Synchronized
        );
        assert_eq!(slot.tick(), CoopPhase::Synchronized);
        assert_eq!(slot.tick(), CoopPhase::Handover);

        // Twin sequential vs rayon parallel gather-apply determinism.
        let mut seq: Vec<FastNpcAgent> = (0..50).map(|i| FastNpcAgent::from_seed(i, 777)).collect();
        let mut par = seq.clone();
        for t in 0..500u64 {
            step_npc_batch_deterministic(&mut seq, t, 1.0 / 60.0, false);
            step_npc_batch_deterministic(&mut par, t, 1.0 / 60.0, true);
        }
        assert_eq!(hash_npc_batch(&seq), hash_npc_batch(&par));

        // Playtest eval sanity.
        let sync = evaluate_impact_sync(
            &[ImpactSyncSample {
                hit_tick: 10,
                hitstop_tick: 10,
                audio_transient_tick: 11,
                vfx_spawn_tick: 10,
                impulse_tick: 11,
            }],
            1.0 / 60.0,
        );
        assert!(sync.all_within_33ms);
        let mut counts = BTreeMap::new();
        counts.insert("light_attack".to_owned(), 9);
        counts.insert("dodge".to_owned(), 1);
        let fun = build_fun_proxy_report(
            PersonaKind::Aggressive,
            counts,
            vec![0.3, 0.7],
            0.0,
            10,
            0.5,
        );
        assert!(fun.dominant_strategy_warning);
    }
}
