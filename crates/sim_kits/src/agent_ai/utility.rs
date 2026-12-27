use super::synapse::{AffectVector, NeuralMemoryGraph};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 5-factor multiplicative Utility AI scoring (`G_cap * M_growth * M_goal * M_mem * M_neural`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UtilityFactors {
    pub g_capability: f32,
    pub m_growth: f32,
    pub m_goal: f32,
    pub m_memory: f32,
    pub m_neural: f32,
}

impl UtilityFactors {
    pub fn total_score(self) -> f32 {
        (self.g_capability.max(0.0)
            * self.m_growth.max(0.0)
            * self.m_goal.max(0.0)
            * self.m_memory.max(0.0)
            * self.m_neural.max(0.0))
        .max(0.0)
    }
}

/// Anti-flicker action rhythm state (`commitment_plateau_sec`, `inertia_bonus`, `Rest Sanctuary`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActionRhythmState {
    pub active_action: Option<String>,
    pub elapsed_sec: f32,
    pub commitment_plateau_sec: f32,
    pub inertia_bonus: f32,
    pub rest_sanctuary_active: bool,
}

impl ActionRhythmState {
    pub fn select_action(
        &mut self,
        candidates: &[(&str, UtilityFactors)],
        affects: &AffectVector,
        graph: &NeuralMemoryGraph,
        dt_sec: f32,
    ) -> Option<(String, f32)> {
        self.elapsed_sec += dt_sec;
        let mut best: Option<(String, f32)> = None;
        for (name, mut factors) in candidates.iter().copied() {
            if self.rest_sanctuary_active && name != "rest" {
                continue;
            }
            factors.m_neural = graph.action_neural_multiplier(affects, name);
            let mut score = factors.total_score();
            if self.active_action.as_deref() == Some(name) {
                score += self.inertia_bonus;
                if self.elapsed_sec < self.commitment_plateau_sec {
                    score *= 1.35;
                }
            }
            if best.as_ref().map(|b| score > b.1).unwrap_or(true) {
                best = Some((name.to_owned(), score));
            }
        }
        if let Some((chosen, _)) = &best
            && self.active_action.as_deref() != Some(chosen.as_str())
        {
            self.active_action = Some(chosen.clone());
            self.elapsed_sec = 0.0;
        }
        best
    }
}

/// Learns repeated player combat/social tendencies so bosses and companions adapt deterministically.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlayPatternTracker {
    pub counts: BTreeMap<String, u32>,
    pub total_observations: u32,
}

impl PlayPatternTracker {
    pub fn observe(&mut self, action_tag: impl Into<String>) {
        *self.counts.entry(action_tag.into()).or_insert(0) += 1;
        self.total_observations = self.total_observations.saturating_add(1);
    }

    pub fn ratio(&self, action_tag: &str) -> f32 {
        if self.total_observations == 0 {
            return 0.0;
        }
        self.counts.get(action_tag).copied().unwrap_or(0) as f32 / self.total_observations as f32
    }

    pub fn dominant_habit(&self) -> Option<(&str, f32)> {
        if self.total_observations == 0 {
            return None;
        }
        self.counts
            .iter()
            .max_by_key(|(k, v)| (*v, std::cmp::Reverse(k.as_str())))
            .map(|(k, v)| (k.as_str(), *v as f32 / self.total_observations as f32))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WardrobeDecision {
    EquipNow,
    KeepInInventory,
}

/// Context/sentiment/warmth-aware personal wardrobe & gift evaluation AI.
pub fn evaluate_wardrobe_gift(
    warmth_rating: f32,
    cold_weather_severity: f32,
    bond_with_giver: f32,
    sentimental_value: f32,
) -> WardrobeDecision {
    let score = warmth_rating * (0.25 + cold_weather_severity * 0.75)
        + bond_with_giver * 0.35
        + sentimental_value * 0.25;
    if score >= 0.65 {
        WardrobeDecision::EquipNow
    } else {
        WardrobeDecision::KeepInInventory
    }
}
