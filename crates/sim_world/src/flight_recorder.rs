use core_ids::EntityId;
use core_schema::{FlightRecorderEntry, FlightRecorderEventKind};
use std::collections::VecDeque;

/// Default ring-buffer retention window (600 ticks = 10 seconds at 60 Hz).
pub const DEFAULT_FLIGHT_RECORDER_CAPACITY: usize = 600;

/// Bounded causal event ring buffer for deterministic debugging and replay (`ADR-011`).
///
/// Intentionally excluded from `SimWorld::state_hash()` so altering recording capacity
/// does not perturb the canonical simulation state hash.
#[derive(Clone, Debug, PartialEq)]
pub struct FlightRecorder {
    entries: VecDeque<FlightRecorderEntry>,
    capacity: usize,
    next_sequence: u64,
}

impl Default for FlightRecorder {
    fn default() -> Self {
        Self::new(DEFAULT_FLIGHT_RECORDER_CAPACITY)
    }
}

impl FlightRecorder {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(capacity.min(4096)),
            capacity,
            next_sequence: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.next_sequence = 0;
    }

    pub fn entries(&self) -> &VecDeque<FlightRecorderEntry> {
        &self.entries
    }

    pub fn record(&mut self, tick: u64, event: FlightRecorderEventKind) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.len() == self.capacity {
            let _ = self.entries.pop_front();
        }
        let seq = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        self.entries.push_back(FlightRecorderEntry {
            tick,
            sequence: seq,
            event,
        });
    }

    pub fn record_custom(
        &mut self,
        tick: u64,
        category: impl Into<String>,
        entity: Option<EntityId>,
        payload: serde_json::Value,
    ) {
        self.record(
            tick,
            FlightRecorderEventKind::Custom {
                category: category.into(),
                entity,
                payload,
            },
        );
    }

    pub fn entries_in_tick_range(
        &self,
        start_tick: u64,
        end_tick: u64,
    ) -> Vec<FlightRecorderEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.tick >= start_tick && entry.tick <= end_tick)
            .cloned()
            .collect()
    }
}
