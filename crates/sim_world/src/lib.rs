//! Layer 1 pure deterministic simulation world (`hecs` + `slotmap` + `ComponentRegistry`).
//! Has zero GPU, window, audio, filesystem, or OS clock dependencies.

mod components;
mod cosmetic;
mod entity_map;
mod extract;
mod flight_recorder;
mod hybrid;
mod registry;
mod replay;
mod schedule;
mod snapshot;
mod world;

pub use components::{ActorMeta, LinearVelocity, PrevTransform, RenderMeshBinding};
pub use cosmetic::{
    ActiveFxEmitter, CosmeticEffect, CosmeticParticleSeed, CosmeticWorld, FxAssetFile,
    FxEmitterSpec, RibbonSample, WeaponRibbonTrail, parse_fx_asset_json,
};
pub use extract::camera_relative_transform_matrix;
pub use flight_recorder::{DEFAULT_FLIGHT_RECORDER_CAPACITY, FlightRecorder};
pub use hybrid::{
    BehaviorRegistry, InputBuffer, InputFrame, RelationKind, RelationTable, SmartObjectAffordance,
    TuningParam, TypedResources, parallel_gather_apply,
};
pub use registry::{ComponentRegistry, ComponentRegistryError};
pub use replay::{ReplayBundle, TickComponentDiff, replay_and_diff};
pub use schedule::{SimPhase, SimPlugin, SimSchedule, SimSystem, SystemStats};
pub use snapshot::{DryRunReport, WorldSnapshot};
pub use world::{SimConfig, SimWorld};

#[cfg(test)]
mod tests {
    use super::*;
    use core_ids::AssetGuid;
    use core_math::{Aabb, Transform, Vec3};
    use core_schema::{EngineCommand, EngineQuery, QueryResponse};

    fn populate_test_world(seed: u64, count: usize) -> SimWorld {
        let mut world = SimWorld::new(SimConfig {
            seed,
            fixed_dt_sec: 1.0 / 60.0,
        });
        let mesh = AssetGuid::from_logical_path("meshes/props/rock.gltf");
        let mat = AssetGuid::from_logical_path("materials/rock.matinst");

        for i in 0..count {
            let pos = Vec3::new(
                world.rng_mut().range_f32(-50.0, 50.0),
                world.rng_mut().range_f32(0.0, 5.0),
                world.rng_mut().range_f32(-50.0, 50.0),
            );
            let vel = Vec3::new(
                world.rng_mut().range_f32(-2.0, 2.0),
                0.0,
                world.rng_mut().range_f32(-2.0, 2.0),
            );
            let yaw_rate = world.rng_mut().range_f32(-1.0, 1.0);
            let id = world.spawn_actor(
                format!("actor_{i}"),
                Some(mesh),
                Transform::from_position(pos),
            );
            world.insert_component(
                id,
                LinearVelocity {
                    linear: vel,
                    yaw_rate_rad_per_sec: yaw_rate,
                },
            );
            world.insert_component(
                id,
                RenderMeshBinding {
                    mesh,
                    material: mat,
                    local_aabb: Aabb::UNIT,
                    transparent: i % 5 == 0,
                },
            );
        }
        world
    }

    #[test]
    fn ten_thousand_tick_twin_determinism() {
        let mut a = populate_test_world(42, 32);
        let mut b = populate_test_world(42, 32);

        for t in 0..10_000 {
            a.step();
            b.step();
            if t == 2500 {
                let ea = a.entities_ordered()[3];
                let eb = b.entities_ordered()[3];
                assert_eq!(ea, eb);
                assert!(a.despawn(ea));
                assert!(b.despawn(eb));
                let _ = a.apply_command(
                    0,
                    &EngineCommand::SetTuningParam {
                        group: "physics".to_owned(),
                        key: "gravity".to_owned(),
                        value: serde_json::json!(-9.81),
                    },
                );
                let _ = b.apply_command(
                    0,
                    &EngineCommand::SetTuningParam {
                        group: "physics".to_owned(),
                        key: "gravity".to_owned(),
                        value: serde_json::json!(-9.81),
                    },
                );
            }
            if t == 5000 {
                let na = a.spawn_actor("reinforcement", None, Transform::IDENTITY);
                let nb = b.spawn_actor("reinforcement", None, Transform::IDENTITY);
                assert_eq!(na, nb);
            }
        }

        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(a.state_hash().len(), 64);
    }

    #[test]
    fn dry_run_is_isolated_and_matches_real_execution() {
        let mut world = populate_test_world(777, 8);
        let initial_hash = world.state_hash();

        let cmds = vec![
            EngineCommand::SpawnActor {
                name: "probe".to_owned(),
                archetype: None,
                transform: Transform::from_position(Vec3::new(10.0, 1.0, 2.0)),
            },
            EngineCommand::SetTuningParam {
                group: "ai".to_owned(),
                key: "aggro_radius".to_owned(),
                value: serde_json::json!(15.0),
            },
        ];

        let report = world.dry_run(&cmds, 120);
        assert_eq!(world.state_hash(), initial_hash);
        assert_eq!(report.pre_hash, initial_hash);
        assert_eq!(report.entity_count_before, 8);
        assert_eq!(report.entity_count_after, 9);
        assert_eq!(report.post_tick, 120);

        let receipts = world.apply_commands(&cmds);
        assert!(receipts.iter().all(|r| r.applied));
        world.step_n(120);
        assert_eq!(world.state_hash(), report.post_hash);
    }

    #[test]
    fn snapshot_and_one_click_restore_preserves_hash_and_future_ids() {
        let mut world = populate_test_world(99, 10);
        let snap = world.snapshot();

        let expected_next_id = world.clone().spawn_empty();

        let to_remove: Vec<_> = world.entities_ordered().into_iter().take(5).collect();
        for id in to_remove {
            assert!(world.despawn(id));
        }
        let _ = world.spawn_empty();
        world.step_n(500);
        assert_ne!(world.state_hash(), snap.state_hash);

        world.restore(&snap);
        assert_eq!(world.state_hash(), snap.state_hash);
        assert_eq!(world.tick(), snap.captured_tick);
        assert_eq!(world.entity_count(), 10);
        assert_eq!(world.spawn_empty(), expected_next_id);
    }

    #[test]
    fn partial_json_patch_and_inspect_entity() {
        let mut world = SimWorld::default();
        let id = world.spawn_actor("npc", None, Transform::IDENTITY);
        world.insert_component(
            id,
            LinearVelocity {
                linear: Vec3::new(3.0, 0.0, 0.0),
                yaw_rate_rad_per_sec: 0.2,
            },
        );

        let receipt = world.apply_command(
            0,
            &EngineCommand::PatchComponent {
                entity: id,
                component: "linear_velocity".to_owned(),
                patch: serde_json::json!({ "yaw_rate_rad_per_sec": 1.5 }),
            },
        );
        assert!(receipt.applied);

        match world.query(&EngineQuery::InspectEntity { entity: id }) {
            QueryResponse::EntitySnapshot(dto) => {
                let vel: LinearVelocity =
                    serde_json::from_value(dto.components["linear_velocity"].clone()).unwrap();
                assert_eq!(vel.linear, Vec3::new(3.0, 0.0, 0.0));
                assert_eq!(vel.yaw_rate_rad_per_sec, 1.5);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn render_frame_packet_interpolates_and_tracks_motion_history() {
        let mut world = SimWorld::new(SimConfig {
            seed: 1,
            fixed_dt_sec: 1.0,
        });
        let mesh = AssetGuid::from_logical_path("meshes/cube.gltf");
        let mat = AssetGuid::from_logical_path("materials/default.matinst");
        let id = world.spawn_actor("mover", None, Transform::IDENTITY);
        world.insert_component(
            id,
            LinearVelocity {
                linear: Vec3::new(10.0, 0.0, 0.0),
                yaw_rate_rad_per_sec: 0.0,
            },
        );
        world.insert_component(
            id,
            RenderMeshBinding {
                mesh,
                material: mat,
                local_aabb: Aabb::UNIT,
                transparent: false,
            },
        );

        world.step();

        let p0 = world.extract_render_packet(0.0);
        let p_mid = world.extract_render_packet(0.5);
        let p1 = world.extract_render_packet(1.0);

        assert_eq!(p0.opaque_draws[0].world_matrix[3][0], 0.0);
        assert_eq!(p_mid.opaque_draws[0].world_matrix[3][0], 5.0);
        assert_eq!(p1.opaque_draws[0].world_matrix[3][0], 10.0);
        assert_eq!(p_mid.opaque_draws[0].prev_world_matrix[3][0], 0.0);
    }

    #[test]
    fn camera_relative_matrix_subtracts_in_f64_at_large_world_offset() {
        let mut world = SimWorld::default();
        let cam_pos = Vec3::new(100_000.0, 2.0, -100_000.0);
        world.camera_mut().position = cam_pos;
        world.camera_mut().target = cam_pos + Vec3::new(0.0, 0.0, 5.0);

        let mesh = AssetGuid::from_logical_path("meshes/cube.gltf");
        let mat = AssetGuid::from_logical_path("materials/default.matinst");
        let entity_pos = Vec3::new(100_003.25, 2.5, -99_996.5);
        let id = world.spawn_actor("far_actor", None, Transform::from_position(entity_pos));
        world.insert_component(
            id,
            RenderMeshBinding {
                mesh,
                material: mat,
                local_aabb: Aabb::UNIT,
                transparent: false,
            },
        );

        let packet = world.extract_render_packet(1.0);
        let rel = packet.opaque_draws[0].camera_relative_matrix[3];
        assert!((rel[0] - 3.25).abs() < 1e-4, "rel.x={}", rel[0]);
        assert!((rel[1] - 0.5).abs() < 1e-4, "rel.y={}", rel[1]);
        assert!((rel[2] - 3.5).abs() < 1e-4, "rel.z={}", rel[2]);
    }

    #[test]
    fn flight_recorder_ring_buffer_evicts_and_matches_across_twin_runs() {
        let mut a = populate_test_world(123, 4);
        let mut b = populate_test_world(123, 4);
        a.step_n(650);
        b.step_n(650);
        assert_eq!(a.flight_recorder().len(), DEFAULT_FLIGHT_RECORDER_CAPACITY);
        assert_eq!(a.flight_recorder(), b.flight_recorder());
        let range = a.flight_recorder().entries_in_tick_range(640, 645);
        assert_eq!(range.len(), 6);

        let mut custom = FlightRecorder::new(3);
        for i in 0..5 {
            custom.record_custom(i, "probe", None, serde_json::json!({"i": i}));
        }
        assert_eq!(custom.len(), 3);
        assert_eq!(custom.entries().front().unwrap().tick, 2);
        assert_eq!(custom.entries().back().unwrap().tick, 4);
    }
}
