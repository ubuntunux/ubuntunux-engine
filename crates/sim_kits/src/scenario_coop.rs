//! Scenario timeline / track playback with `ControlMode` isolation and multi-actor
//! synchronized coop action slot handover state machine (`Phase 2-B`).

use core_ids::EntityId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    #[default]
    Gameplay,
    ScenarioCutscene,
    CoopSynced,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TimelineEvent {
    pub tick: u64,
    pub track_id: String,
    pub cue: String,
    pub payload: serde_json::Value,
}

/// Deterministic timeline scheduler isolating player input under `ControlMode`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioTimeline {
    pub id: String,
    pub duration_ticks: u64,
    pub current_tick: u64,
    pub active: bool,
    pub control_mode: ControlMode,
    pub events: Vec<TimelineEvent>,
}

impl ScenarioTimeline {
    pub fn start(&mut self) {
        self.current_tick = 0;
        self.active = true;
        self.control_mode = ControlMode::ScenarioCutscene;
    }

    pub fn step(&mut self) -> Vec<TimelineEvent> {
        if !self.active {
            return Vec::new();
        }
        let fired: Vec<TimelineEvent> = self
            .events
            .iter()
            .filter(|e| e.tick == self.current_tick)
            .cloned()
            .collect();
        self.current_tick += 1;
        if self.current_tick >= self.duration_ticks {
            self.active = false;
            self.control_mode = ControlMode::Gameplay;
        }
        fired
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoopPhase {
    Idle,
    WaitingForPartner,
    Synchronized,
    Handover,
}

/// Multi-actor synchronized action slot with clean pose handover (`Phase 2-B`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CoopActionSlot {
    pub action_id: String,
    pub required_participants: usize,
    pub participants: BTreeMap<String, EntityId>,
    pub phase: Option<CoopPhase>,
    pub remaining_ticks: u32,
}

impl CoopActionSlot {
    pub fn new(action_id: impl Into<String>, required_participants: usize) -> Self {
        Self {
            action_id: action_id.into(),
            required_participants: required_participants.max(2),
            participants: BTreeMap::new(),
            phase: Some(CoopPhase::Idle),
            remaining_ticks: 0,
        }
    }

    pub fn join(
        &mut self,
        role: impl Into<String>,
        entity: EntityId,
        duration_ticks: u32,
    ) -> CoopPhase {
        self.participants.insert(role.into(), entity);
        let next = if self.participants.len() >= self.required_participants {
            self.remaining_ticks = duration_ticks;
            CoopPhase::Synchronized
        } else {
            CoopPhase::WaitingForPartner
        };
        self.phase = Some(next);
        next
    }

    pub fn tick(&mut self) -> CoopPhase {
        let cur = self.phase.unwrap_or(CoopPhase::Idle);
        let next = match cur {
            CoopPhase::Synchronized => {
                self.remaining_ticks = self.remaining_ticks.saturating_sub(1);
                if self.remaining_ticks == 0 {
                    CoopPhase::Handover
                } else {
                    CoopPhase::Synchronized
                }
            }
            CoopPhase::Handover => {
                self.participants.clear();
                CoopPhase::Idle
            }
            other => other,
        };
        self.phase = Some(next);
        next
    }
}
