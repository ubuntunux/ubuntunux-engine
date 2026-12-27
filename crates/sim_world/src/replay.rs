//! Time-travel `ReplayBundle` and 1-tick component diff debugger (`ADR-011`).

use crate::hybrid::InputFrame;
use crate::{SimWorld, WorldSnapshot};
use core_ids::EntityId;
use core_schema::{EngineQuery, QueryResponse};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Minimal reproducible bundle emitted by `FlightRecorder` watchdogs or tests.
#[derive(Clone, Debug)]
pub struct ReplayBundle {
    pub label: String,
    pub initial_snapshot: WorldSnapshot,
    pub input_frames: Vec<InputFrame>,
    pub total_ticks: u64,
}

/// Single component field change between tick `T-1` and tick `T`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TickComponentDiff {
    pub tick: u64,
    pub entity: EntityId,
    pub component: String,
    pub before: serde_json::Value,
    pub after: serde_json::Value,
}

/// Replays `bundle` from `initial_snapshot`, collecting exact 1-tick component JSON diffs
/// across `[start_tick..=end_tick]` optionally filtered to a single `entity_filter`.
pub fn replay_and_diff<F>(
    world: &mut SimWorld,
    bundle: &ReplayBundle,
    start_tick: u64,
    end_tick: u64,
    entity_filter: Option<EntityId>,
    mut step_with_inputs: F,
) -> Vec<TickComponentDiff>
where
    F: FnMut(&mut SimWorld, u64, &[InputFrame]),
{
    world.restore(&bundle.initial_snapshot);
    let mut frames_by_tick: BTreeMap<u64, Vec<InputFrame>> = BTreeMap::new();
    for frame in &bundle.input_frames {
        frames_by_tick.entry(frame.tick).or_default().push(*frame);
    }
    for bucket in frames_by_tick.values_mut() {
        bucket.sort_by_key(|f| f.player_id);
    }

    let snapshot_entities =
        |w: &SimWorld| -> BTreeMap<EntityId, BTreeMap<String, serde_json::Value>> {
            let mut out = BTreeMap::new();
            for eid in w.entities_ordered() {
                if entity_filter.is_some() && entity_filter != Some(eid) {
                    continue;
                }
                if let QueryResponse::EntitySnapshot(dto) =
                    w.query(&EngineQuery::InspectEntity { entity: eid })
                {
                    out.insert(eid, dto.components);
                }
            }
            out
        };

    let mut prev_state = snapshot_entities(world);
    let mut diffs = Vec::new();
    let max_tick = end_tick.min(bundle.total_ticks);

    for tick in 0..=max_tick {
        let inputs = frames_by_tick.get(&tick).map(Vec::as_slice).unwrap_or(&[]);
        step_with_inputs(world, tick, inputs);

        if tick + 1 >= start_tick && tick <= max_tick {
            let curr_state = snapshot_entities(world);
            for (eid, curr_comps) in &curr_state {
                let prev_comps = prev_state.get(eid);
                for (comp_name, after_val) in curr_comps {
                    let before_val = prev_comps
                        .and_then(|m| m.get(comp_name))
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    if &before_val != after_val {
                        diffs.push(TickComponentDiff {
                            tick: world.tick(),
                            entity: *eid,
                            component: comp_name.clone(),
                            before: before_val,
                            after: after_val.clone(),
                        });
                    }
                }
            }
            prev_state = curr_state;
        } else if tick + 2 >= start_tick {
            prev_state = snapshot_entities(world);
        }
    }

    diffs
}
