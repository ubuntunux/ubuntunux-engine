//! Cross-genre vertical slice (`game_next`: "Hearth & Ruin Frontier") proving
//! `ubuntunux-engine` generality alongside `GoldenHammer` (`Phase 6`).

pub mod app;
pub mod domain;

#[cfg(test)]
mod tests {
    use super::domain::sim::{FrontierSim, run_parallel_balance};
    use super::domain::{
        default_catalog, default_studio_presets, dump_game_next_schemas, validate_frontier_catalog,
    };
    use core_schema::TuningStore;

    #[test]
    fn frontier_catalog_validates_and_dumps_schemas() {
        let cat = default_catalog();
        let diags = validate_frontier_catalog(&cat);
        assert!(diags.is_empty(), "expected clean catalog, got {diags:?}");
        let schemas = dump_game_next_schemas();
        assert!(schemas.contains_key("FrontierCatalog"));
        assert!(schemas.contains_key("MarketState"));
        assert!(schemas.contains_key("FrontierBalanceReport"));
    }

    #[test]
    fn frontier_sim_twin_determinism_utility_brain_economy_and_storylets() {
        let cat = default_catalog();
        let tuning = TuningStore::new();
        let mut a = FrontierSim::new(cat.clone(), tuning.clone(), 4242);
        let mut b = FrontierSim::new(cat, tuning, 4242);
        for _ in 0..240 {
            a.step_tick(None);
            b.step_tick(None);
        }
        assert_eq!(a.state_hash_blake3(), b.state_hash_blake3());
        assert_eq!(a.plugin_invocations(), 240);
        assert!(!a.action_counts.is_empty());
        assert!(!a.storylet_tone_counts.is_empty());
    }

    #[test]
    fn frontier_parallel_balance_ab_presets_diverge_measurably() {
        let cat = default_catalog();
        let presets = default_studio_presets(&cat);
        assert_eq!(presets.len(), 2);

        let build_tuning = |idx: usize| {
            let mut t = TuningStore::new();
            for (g, kvs) in &presets[idx].values {
                for (k, v) in kvs {
                    t.set(g.clone(), k.clone(), v.clone());
                }
            }
            t
        };

        let rep_a = run_parallel_balance(&cat, &build_tuning(0), 200, 100);
        let rep_b = run_parallel_balance(&cat, &build_tuning(1), 200, 100);
        assert_eq!(
            rep_a.action_distribution.len(),
            5,
            "expected all 5 UtilityBrain actions active, got {:?}",
            rep_a.action_distribution
        );
        assert!(
            rep_a.action_entropy_bits >= 1.5,
            "expected entropy >= 1.5, got {}",
            rep_a.action_entropy_bits
        );
        assert!(
            (rep_a.survival_rate - rep_b.survival_rate).abs() > 0.01
                || (rep_a.mean_gold - rep_b.mean_gold).abs() > 1.0,
            "presets A and B should produce measurable balance differences: A={rep_a:?}, B={rep_b:?}"
        );
    }
}
