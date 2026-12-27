use crate::command::{CommandReceipt, EngineCommand};
use crate::diagnostic::Diagnostic;
use crate::frame_packet::RenderFramePacket;
use crate::query::{EngineQuery, QueryResponse};
use crate::telemetry::{FlightRecorderEntry, OffscreenRenderTelemetry, ScreenSpaceEntityBbox};
use crate::tuning::TuningParamDescriptor;
use schemars::schema_for;
use std::collections::BTreeMap;

/// Generates JSON Schemas for all public protocol and data-boundary types.
/// Ordered canonically by schema name.
pub fn dump_all_schemas() -> BTreeMap<String, serde_json::Value> {
    let mut schemas = BTreeMap::new();
    let insert = |map: &mut BTreeMap<String, serde_json::Value>,
                  name: &str,
                  schema: schemars::Schema| {
        let value = serde_json::to_value(schema).expect("schemars::Schema must serialize to JSON");
        map.insert(name.to_owned(), value);
    };

    insert(&mut schemas, "EngineCommand", schema_for!(EngineCommand));
    insert(&mut schemas, "CommandReceipt", schema_for!(CommandReceipt));
    insert(&mut schemas, "EngineQuery", schema_for!(EngineQuery));
    insert(&mut schemas, "QueryResponse", schema_for!(QueryResponse));
    insert(&mut schemas, "Diagnostic", schema_for!(Diagnostic));
    insert(
        &mut schemas,
        "TuningParamDescriptor",
        schema_for!(TuningParamDescriptor),
    );
    insert(
        &mut schemas,
        "RenderFramePacket",
        schema_for!(RenderFramePacket),
    );
    insert(
        &mut schemas,
        "ScreenSpaceEntityBbox",
        schema_for!(ScreenSpaceEntityBbox),
    );
    insert(
        &mut schemas,
        "OffscreenRenderTelemetry",
        schema_for!(OffscreenRenderTelemetry),
    );
    insert(
        &mut schemas,
        "FlightRecorderEntry",
        schema_for!(FlightRecorderEntry),
    );
    schemas
}
