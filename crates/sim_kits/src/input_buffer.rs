//! Deterministic action input buffer queue (`Phase 9-A`).

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BufferedInput {
    pub action_tag: String,
    pub issued_tick: u64,
    pub expires_at_tick: u64,
    pub priority: u8,
}

#[derive(Clone, Debug)]
pub struct InputBufferQueue {
    entries: VecDeque<BufferedInput>,
    pub default_window_ticks: u64,
}

impl Default for InputBufferQueue {
    fn default() -> Self {
        Self::new(10)
    }
}

impl InputBufferQueue {
    pub fn new(default_window_ticks: u64) -> Self {
        Self {
            entries: VecDeque::new(),
            default_window_ticks: default_window_ticks.max(1),
        }
    }

    pub fn push(&mut self, action_tag: impl Into<String>, current_tick: u64, priority: u8) {
        self.prune_expired(current_tick);
        self.entries.push_back(BufferedInput {
            action_tag: action_tag.into(),
            issued_tick: current_tick,
            expires_at_tick: current_tick + self.default_window_ticks,
            priority,
        });
    }

    pub fn prune_expired(&mut self, current_tick: u64) {
        self.entries.retain(|e| e.expires_at_tick >= current_tick);
    }

    /// Consumes the highest-priority (earliest tie-break) buffered input matching `allowed_tags`.
    pub fn consume_matching(&mut self, current_tick: u64, allowed_tags: &[&str]) -> Option<String> {
        self.prune_expired(current_tick);
        let mut best_idx: Option<usize> = None;
        for (i, e) in self.entries.iter().enumerate() {
            let allowed = allowed_tags.is_empty() || allowed_tags.contains(&e.action_tag.as_str());
            if !allowed {
                continue;
            }
            let replace = match best_idx {
                None => true,
                Some(bi) => {
                    let prev = &self.entries[bi];
                    e.priority > prev.priority
                        || (e.priority == prev.priority && e.issued_tick < prev.issued_tick)
                }
            };
            if replace {
                best_idx = Some(i);
            }
        }
        best_idx
            .and_then(|i| self.entries.remove(i))
            .map(|e| e.action_tag)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
