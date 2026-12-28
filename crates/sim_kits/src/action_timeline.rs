//! Generic `Startup / Active / Recovery / CancelWindow` action timeline state machine (`Phase 9-A`).

use crate::input_buffer::InputBufferQueue;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionPhase {
    #[default]
    Idle,
    Startup,
    Active,
    Recovery,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ActionCancelWindow {
    pub start_tick: u32,
    pub end_tick: u32,
    pub allowed_tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActionTimelineDef {
    pub id: String,
    pub startup_ticks: u32,
    pub active_ticks: u32,
    pub recovery_ticks: u32,
    #[serde(default)]
    pub cancel_windows: Vec<ActionCancelWindow>,
    #[serde(default)]
    pub stamina_cost: f32,
    #[serde(default)]
    pub cooldown_ticks: u32,
}

impl ActionTimelineDef {
    pub fn total_ticks(&self) -> u32 {
        self.startup_ticks + self.active_ticks + self.recovery_ticks
    }

    pub fn phase_at(&self, elapsed: u32) -> ActionPhase {
        if elapsed < self.startup_ticks {
            ActionPhase::Startup
        } else if elapsed < self.startup_ticks + self.active_ticks {
            ActionPhase::Active
        } else if elapsed < self.total_ticks() {
            ActionPhase::Recovery
        } else {
            ActionPhase::Idle
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ActionTimelineState {
    active_def: Option<ActionTimelineDef>,
    elapsed_ticks: u32,
    cooldowns: BTreeMap<String, u64>,
    pub cancel_count: u32,
}

impl ActionTimelineState {
    pub fn current_action_id(&self) -> Option<&str> {
        self.active_def.as_ref().map(|d| d.id.as_str())
    }

    pub fn phase(&self) -> ActionPhase {
        match &self.active_def {
            Some(def) => def.phase_at(self.elapsed_ticks),
            None => ActionPhase::Idle,
        }
    }

    pub fn elapsed_ticks(&self) -> u32 {
        self.elapsed_ticks
    }

    pub fn can_cancel_into(&self, tag: &str) -> bool {
        let Some(def) = &self.active_def else {
            return true;
        };
        if def.phase_at(self.elapsed_ticks) == ActionPhase::Idle {
            return true;
        }
        def.cancel_windows.iter().any(|w| {
            self.elapsed_ticks >= w.start_tick
                && self.elapsed_ticks <= w.end_tick
                && w.allowed_tags.iter().any(|t| t == tag)
        })
    }

    pub fn try_start_or_cancel(&mut self, def: &ActionTimelineDef, current_tick: u64) -> bool {
        if let Some(&ready_at) = self.cooldowns.get(&def.id)
            && current_tick < ready_at
        {
            return false;
        }
        let was_active = self.active_def.is_some();
        if was_active && !self.can_cancel_into(&def.id) {
            return false;
        }
        if was_active {
            self.cancel_count += 1;
        }
        if def.cooldown_ticks > 0 {
            self.cooldowns
                .insert(def.id.clone(), current_tick + u64::from(def.cooldown_ticks));
        }
        self.active_def = Some(def.clone());
        self.elapsed_ticks = 0;
        true
    }

    pub fn step_tick(&mut self) -> ActionPhase {
        let Some(def) = &self.active_def else {
            return ActionPhase::Idle;
        };
        self.elapsed_ticks += 1;
        let p = def.phase_at(self.elapsed_ticks);
        if p == ActionPhase::Idle {
            self.active_def = None;
            self.elapsed_ticks = 0;
        }
        p
    }

    /// Consumes the highest-priority valid buffered action that can start or cancel right now.
    pub fn consume_buffered(
        &mut self,
        buf: &mut InputBufferQueue,
        defs: &BTreeMap<String, ActionTimelineDef>,
        current_tick: u64,
    ) -> Option<String> {
        let allowed: Vec<&str> = defs
            .keys()
            .filter(|k| self.can_cancel_into(k))
            .map(String::as_str)
            .collect();
        if allowed.is_empty() {
            return None;
        }
        let tag = buf.consume_matching(current_tick, &allowed)?;
        let def = defs.get(&tag)?;
        self.try_start_or_cancel(def, current_tick).then_some(tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_cancel_window_consumes_buffered_input() {
        let mut defs = BTreeMap::new();
        let slash = ActionTimelineDef {
            id: "slash".to_owned(),
            startup_ticks: 4,
            active_ticks: 4,
            recovery_ticks: 8,
            cancel_windows: vec![ActionCancelWindow {
                start_tick: 6,
                end_tick: 12,
                allowed_tags: vec!["dodge".to_owned()],
            }],
            stamina_cost: 10.0,
            cooldown_ticks: 0,
        };
        let dodge = ActionTimelineDef {
            id: "dodge".to_owned(),
            startup_ticks: 2,
            active_ticks: 6,
            recovery_ticks: 4,
            cancel_windows: Vec::new(),
            stamina_cost: 12.0,
            cooldown_ticks: 0,
        };
        defs.insert("slash".to_owned(), slash.clone());
        defs.insert("dodge".to_owned(), dodge);

        let mut st = ActionTimelineState::default();
        let mut buf = InputBufferQueue::new(10);
        assert!(st.try_start_or_cancel(&slash, 0));
        assert_eq!(st.phase(), ActionPhase::Startup);
        buf.push("dodge", 2, 10);
        assert!(st.consume_buffered(&mut buf, &defs, 2).is_none());
        for _ in 0..6 {
            st.step_tick();
        }
        assert_eq!(
            st.consume_buffered(&mut buf, &defs, 6).as_deref(),
            Some("dodge")
        );
        assert_eq!(st.cancel_count, 1);
    }
}
