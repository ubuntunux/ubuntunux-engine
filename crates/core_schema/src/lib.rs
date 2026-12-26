//! Layer 0 protocol and data-boundary schemas shared across simulation,
//! rendering, CLI, tests, and MCP tooling.

mod command;
mod diagnostic;
mod frame_packet;
mod query;
mod registry;
mod tuning;

pub use command::{CommandReceipt, EngineCommand};
pub use diagnostic::{Diagnostic, Severity};
pub use frame_packet::{
    CameraState, DebugPrimitive, DrawItem, EnvironmentFrameState, RenderFramePacket, UiDrawCmd,
};
pub use query::{EngineQuery, EntitySnapshotDto, QueryResponse, WorldSummaryData};
pub use registry::dump_all_schemas;
pub use tuning::{TuningParamDescriptor, TuningStore};

#[cfg(test)]
mod tests {
    use super::*;
    use core_ids::{AssetGuid, EntityId};
    use core_math::{Aabb, Transform, Vec3};

    #[test]
    fn dump_all_schemas_produces_valid_json_schema_objects() {
        let schemas = dump_all_schemas();
        let expected = [
            "CommandReceipt",
            "Diagnostic",
            "EngineCommand",
            "EngineQuery",
            "QueryResponse",
            "RenderFramePacket",
            "TuningParamDescriptor",
        ];
        for key in expected {
            let schema = schemas.get(key).expect("missing expected schema");
            let obj = schema.as_object().expect("schema must be a JSON object");
            assert!(obj.contains_key("$schema"), "{key} missing $schema");
            assert!(obj.contains_key("title"), "{key} missing title");
            assert!(
                obj.contains_key("properties")
                    || obj.contains_key("oneOf")
                    || obj.contains_key("$defs"),
                "{key} has empty schema body"
            );
        }
    }

    #[test]
    fn command_query_and_frame_packet_roundtrip_json() {
        let scene = AssetGuid::from_logical_path("scenes/demo_day.scene");
        let cmds = [
            EngineCommand::LoadScene { scene },
            EngineCommand::SpawnActor {
                name: "hero".to_owned(),
                archetype: Some(scene),
                transform: Transform::from_position(Vec3::new(1.0, 2.0, 3.0)),
            },
            EngineCommand::PatchComponent {
                entity: EntityId::new(0, 1),
                component: "linear_velocity".to_owned(),
                patch: serde_json::json!({"yaw_rate_rad_per_sec": 0.5}),
            },
            EngineCommand::StepSimulation { ticks: 60 },
        ];
        for cmd in &cmds {
            let encoded = serde_json::to_string(cmd).unwrap();
            let decoded: EngineCommand = serde_json::from_str(&encoded).unwrap();
            assert_eq!(&decoded, cmd);
        }

        let query = EngineQuery::CaptureFramePacket { alpha: 0.5 };
        let q_json = serde_json::to_string(&query).unwrap();
        assert_eq!(serde_json::from_str::<EngineQuery>(&q_json).unwrap(), query);

        let packet = RenderFramePacket {
            tick: 10,
            alpha: 0.5,
            camera: CameraState::default(),
            environment: EnvironmentFrameState::default(),
            opaque_draws: vec![DrawItem {
                entity: EntityId::new(0, 1),
                mesh: scene,
                material: scene,
                world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                prev_world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                world_aabb: Aabb::UNIT,
                skin_offset: None,
                skin_count: 0,
            }],
            transparent_draws: vec![],
            skin_matrices: vec![],
            ui_primitives: vec![],
            debug_primitives: vec![DebugPrimitive::Aabb {
                aabb: Aabb::UNIT,
                color_rgba: [1.0, 0.0, 0.0, 1.0],
            }],
        };
        let p_json = serde_json::to_string(&packet).unwrap();
        let p_decoded: RenderFramePacket = serde_json::from_str(&p_json).unwrap();
        assert_eq!(p_decoded, packet);
    }
}
