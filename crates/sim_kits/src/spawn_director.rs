//! Deterministic `SeededRng` weighted wave/encounter spawn director (`Phase 9-A`).

use core_math::SeededRng;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpawnPoolEntry {
    pub archetype_id: String,
    pub weight: f32,
    pub budget_cost: f32,
    pub min_threat: f32,
    pub max_concurrent: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpawnDirectorConfig {
    pub wave_budget: f32,
    pub max_total_active: u32,
    pub pool: Vec<SpawnPoolEntry>,
}

impl SpawnDirectorConfig {
    pub fn default_skirmish_pool() -> Self {
        Self {
            wave_budget: 12.0,
            max_total_active: 10,
            pool: vec![
                SpawnPoolEntry {
                    archetype_id: "trooper".to_owned(),
                    weight: 4.0,
                    budget_cost: 1.5,
                    min_threat: 0.0,
                    max_concurrent: 6,
                },
                SpawnPoolEntry {
                    archetype_id: "skirmisher".to_owned(),
                    weight: 2.5,
                    budget_cost: 2.5,
                    min_threat: 0.25,
                    max_concurrent: 4,
                },
                SpawnPoolEntry {
                    archetype_id: "champion".to_owned(),
                    weight: 1.0,
                    budget_cost: 5.0,
                    min_threat: 0.65,
                    max_concurrent: 1,
                },
            ],
        }
    }
}

#[derive(Clone, Debug)]
pub struct WeightedSpawnDirector {
    pub config: SpawnDirectorConfig,
}

impl WeightedSpawnDirector {
    pub fn new(config: SpawnDirectorConfig) -> Self {
        Self { config }
    }

    /// Deterministically selects a wave of archetype IDs respecting threat, budget & concurrency.
    pub fn spawn_wave(
        &self,
        threat_level: f32,
        active_counts: &BTreeMap<String, u32>,
        rng: &mut SeededRng,
    ) -> Vec<String> {
        let mut remaining_budget = self.config.wave_budget;
        let mut counts = active_counts.clone();
        let mut total_active: u32 = counts.values().copied().sum();
        let mut spawned = Vec::new();

        while total_active < self.config.max_total_active && remaining_budget > 0.0 {
            let candidates: Vec<&SpawnPoolEntry> = self
                .config
                .pool
                .iter()
                .filter(|e| {
                    e.weight > 0.0
                        && e.budget_cost <= remaining_budget
                        && e.min_threat <= threat_level
                        && counts.get(&e.archetype_id).copied().unwrap_or(0) < e.max_concurrent
                })
                .collect();
            if candidates.is_empty() {
                break;
            }
            let total_w: f32 = candidates.iter().map(|c| c.weight).sum();
            let mut roll = rng.next_f32() * total_w;
            let mut chosen = candidates[candidates.len() - 1];
            for c in &candidates {
                if roll <= c.weight {
                    chosen = c;
                    break;
                }
                roll -= c.weight;
            }
            remaining_budget -= chosen.budget_cost;
            *counts.entry(chosen.archetype_id.clone()).or_insert(0) += 1;
            total_active += 1;
            spawned.push(chosen.archetype_id.clone());
        }
        spawned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_director_respects_budget_threat_and_seed_determinism() {
        let dir = WeightedSpawnDirector::new(SpawnDirectorConfig::default_skirmish_pool());
        let active = BTreeMap::new();
        let mut ra = SeededRng::from_seed(99);
        let mut rb = SeededRng::from_seed(99);
        let wa = dir.spawn_wave(0.1, &active, &mut ra);
        let wb = dir.spawn_wave(0.1, &active, &mut rb);
        assert_eq!(wa, wb);
        assert!(!wa.is_empty());
        assert!(!wa.iter().any(|id| id == "champion"), "threat gate blocked");
    }
}
