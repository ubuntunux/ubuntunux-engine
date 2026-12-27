//! Parallel Monte Carlo balance sweep for `game_next` ("Hearth & Ruin Frontier").

use super::FrontierCatalog;
use super::sim::FrontierSim;
use core_schema::TuningStore;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrontierBalanceReport {
    pub runs: usize,
    pub survival_rate: f32,
    pub victory_rate: f32,
    pub mean_gold: f32,
    pub mean_relics: f32,
    pub mean_guardians_defeated: f32,
    pub action_entropy_bits: f32,
    pub action_distribution: BTreeMap<String, f32>,
    pub storylet_tone_distribution: BTreeMap<String, f32>,
}

/// Runs `runs` independent deterministic expeditions in parallel using `rayon`.
pub fn run_parallel_balance(
    catalog: &FrontierCatalog,
    tuning: &TuningStore,
    runs: usize,
    base_seed: u64,
) -> FrontierBalanceReport {
    let total_ticks =
        u64::from(catalog.rules.expedition_days) * u64::from(catalog.rules.ticks_per_day);
    let results: Vec<_> = (0..runs)
        .into_par_iter()
        .map(|i| {
            let mut sim = FrontierSim::new(catalog.clone(), tuning.clone(), base_seed + i as u64);
            for _ in 0..total_ticks {
                sim.step_tick(None);
                if !sim.alive {
                    break;
                }
            }
            (
                sim.alive,
                sim.relics_secured >= catalog.economy.target_relics,
                sim.gold,
                sim.relics_secured,
                sim.guardians_defeated,
                sim.action_counts,
                sim.storylet_tone_counts,
            )
        })
        .collect();

    let n = runs.max(1) as f32;
    let mut survived = 0usize;
    let mut victories = 0usize;
    let mut sum_gold = 0.0_f32;
    let mut sum_relics = 0.0_f32;
    let mut sum_guardians = 0.0_f32;
    let mut action_totals: BTreeMap<String, u64> = BTreeMap::new();
    let mut tone_totals: BTreeMap<String, u64> = BTreeMap::new();

    for (alive, won, gold, relics, guard, acts, tones) in results {
        if alive {
            survived += 1;
        }
        if won {
            victories += 1;
        }
        sum_gold += gold;
        sum_relics += relics as f32;
        sum_guardians += guard as f32;
        for (k, v) in acts {
            *action_totals.entry(k).or_insert(0) += u64::from(v);
        }
        for (k, v) in tones {
            *tone_totals.entry(k).or_insert(0) += u64::from(v);
        }
    }

    let total_acts: f32 = action_totals.values().sum::<u64>().max(1) as f32;
    let mut action_distribution = BTreeMap::new();
    let mut entropy = 0.0_f32;
    for (k, v) in action_totals {
        let p = v as f32 / total_acts;
        if p > 0.0 {
            entropy -= p * p.log2();
        }
        action_distribution.insert(k, p);
    }
    let total_tones: f32 = tone_totals.values().sum::<u64>().max(1) as f32;
    let mut storylet_tone_distribution = BTreeMap::new();
    for (k, v) in tone_totals {
        storylet_tone_distribution.insert(k, v as f32 / total_tones);
    }

    FrontierBalanceReport {
        runs,
        survival_rate: survived as f32 / n,
        victory_rate: victories as f32 / n,
        mean_gold: sum_gold / n,
        mean_relics: sum_relics / n,
        mean_guardians_defeated: sum_guardians / n,
        action_entropy_bits: entropy,
        action_distribution,
        storylet_tone_distribution,
    }
}
