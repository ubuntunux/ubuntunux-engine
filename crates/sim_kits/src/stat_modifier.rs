//! Deterministic `Base / Add / Mul / Timed` stat modifier stack (`Phase 9-A`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModifierOp {
    Add,
    Mul,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StatModifier {
    pub id: String,
    pub stat_key: String,
    pub op: ModifierOp,
    pub value: f32,
    #[serde(default)]
    pub remaining_ticks: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct StatModifierStack {
    bases: BTreeMap<String, f32>,
    modifiers: Vec<StatModifier>,
    pub expired_count: u32,
}

impl StatModifierStack {
    pub fn set_base(&mut self, stat_key: impl Into<String>, value: f32) {
        self.bases.insert(stat_key.into(), value);
    }

    pub fn add_modifier(&mut self, modifier: StatModifier) {
        self.remove_by_id(&modifier.id);
        self.modifiers.push(modifier);
    }

    pub fn remove_by_id(&mut self, id: &str) {
        self.modifiers.retain(|m| m.id != id);
    }

    pub fn step_tick(&mut self) {
        let mut kept = Vec::with_capacity(self.modifiers.len());
        for mut m in self.modifiers.drain(..) {
            if let Some(ref mut ticks) = m.remaining_ticks {
                if *ticks <= 1 {
                    self.expired_count += 1;
                    continue;
                }
                *ticks -= 1;
            }
            kept.push(m);
        }
        self.modifiers = kept;
    }

    /// Evaluates `(base + sum_add) * prod(1.0 + mul)` deterministically.
    pub fn evaluate(&self, stat_key: &str) -> f32 {
        let base = self.bases.get(stat_key).copied().unwrap_or(0.0);
        let mut add = 0.0_f32;
        let mut mul = 1.0_f32;
        for m in &self.modifiers {
            if m.stat_key == stat_key {
                match m.op {
                    ModifierOp::Add => add += m.value,
                    ModifierOp::Mul => mul *= 1.0 + m.value,
                }
            }
        }
        (base + add) * mul
    }

    pub fn active_modifier_count(&self) -> usize {
        self.modifiers.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_stack_applies_add_mul_and_expires_timed() {
        let mut s = StatModifierStack::default();
        s.set_base("damage", 100.0);
        s.add_modifier(StatModifier {
            id: "flat".to_owned(),
            stat_key: "damage".to_owned(),
            op: ModifierOp::Add,
            value: 20.0,
            remaining_ticks: None,
        });
        s.add_modifier(StatModifier {
            id: "buff".to_owned(),
            stat_key: "damage".to_owned(),
            op: ModifierOp::Mul,
            value: 0.25,
            remaining_ticks: Some(2),
        });
        assert!((s.evaluate("damage") - 150.0).abs() < 1e-4);
        s.step_tick();
        assert_eq!(s.active_modifier_count(), 2);
        s.step_tick();
        assert_eq!(s.active_modifier_count(), 1);
        assert!((s.evaluate("damage") - 120.0).abs() < 1e-4);
    }
}
