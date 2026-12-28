//! Data-driven `TacticalFsm` + `AiProfile` response curves + `PlayPatternTracker` hook (`Phase 9-A`).

use crate::agent_ai::PlayPatternTracker;
use core_math::SeededRng;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TacticalState {
    #[default]
    Idle,
    Patrol,
    Approach,
    Strafe,
    Commit,
    Retreat,
    Recover,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ResponseCurvePoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AiResponseCurve {
    pub name: String,
    pub points: Vec<ResponseCurvePoint>,
}

impl AiResponseCurve {
    pub fn evaluate(&self, x: f32) -> f32 {
        let Some(first) = self.points.first() else {
            return 0.0;
        };
        if self.points.len() == 1 || x <= first.x {
            return first.y;
        }
        let last = &self.points[self.points.len() - 1];
        if x >= last.x {
            return last.y;
        }
        for w in self.points.windows(2) {
            if x >= w[0].x && x <= w[1].x {
                let t = ((x - w[0].x) / (w[1].x - w[0].x).max(1e-6)).clamp(0.0, 1.0);
                return w[0].y + (w[1].y - w[0].y) * t;
            }
        }
        last.y
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AiProfile {
    pub id: String,
    pub preferred_range_m: f32,
    pub retreat_hp_ratio: f32,
    pub aggression: f32,
    pub strafe_bias: f32,
    pub attack_curve: AiResponseCurve,
    pub retreat_curve: AiResponseCurve,
    pub counter_habit_threshold: f32,
}

impl AiProfile {
    pub fn default_skirmisher() -> Self {
        Self {
            id: "skirmisher".to_owned(),
            preferred_range_m: 3.2,
            retreat_hp_ratio: 0.25,
            aggression: 0.65,
            strafe_bias: 0.4,
            attack_curve: AiResponseCurve {
                name: "attack_by_range".to_owned(),
                points: vec![
                    ResponseCurvePoint { x: 0.0, y: 0.95 },
                    ResponseCurvePoint { x: 3.5, y: 0.72 },
                    ResponseCurvePoint { x: 8.0, y: 0.12 },
                ],
            },
            retreat_curve: AiResponseCurve {
                name: "retreat_by_hp".to_owned(),
                points: vec![
                    ResponseCurvePoint { x: 0.0, y: 0.98 },
                    ResponseCurvePoint { x: 0.25, y: 0.65 },
                    ResponseCurvePoint { x: 0.7, y: 0.05 },
                ],
            },
            counter_habit_threshold: 0.55,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TacticalObservation {
    pub distance_m: f32,
    pub self_hp_ratio: f32,
    pub self_stamina_ratio: f32,
    pub target_attacking: bool,
    pub ally_count_nearby: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TacticalFsm {
    pub state: TacticalState,
    pub ticks_in_state: u32,
    pub transitions: u32,
}

impl TacticalFsm {
    pub fn decide(
        &mut self,
        profile: &AiProfile,
        obs: &TacticalObservation,
        tracker: Option<&PlayPatternTracker>,
        rng: &mut SeededRng,
    ) -> (TacticalState, &'static str) {
        let retreat_score = profile.retreat_curve.evaluate(obs.self_hp_ratio);
        let attack_score = profile.attack_curve.evaluate(obs.distance_m) * profile.aggression;
        let habit_counter = tracker
            .and_then(|t| t.dominant_habit())
            .is_some_and(|(_, ratio)| ratio >= profile.counter_habit_threshold);

        let (next, intent) = if obs.self_stamina_ratio < 0.15 {
            (TacticalState::Recover, "recover_stamina")
        } else if obs.self_hp_ratio <= profile.retreat_hp_ratio && retreat_score > 0.5 {
            (TacticalState::Retreat, "disengage_low_hp")
        } else if obs.target_attacking && habit_counter {
            (TacticalState::Strafe, "counter_habit_evade")
        } else if obs.distance_m > profile.preferred_range_m + 1.5 {
            (TacticalState::Approach, "close_distance")
        } else if attack_score > 0.35 + rng.next_f32() * 0.2 {
            (TacticalState::Commit, "commit_action")
        } else if rng.next_f32() < profile.strafe_bias {
            (TacticalState::Strafe, "strafe_pressure")
        } else {
            (TacticalState::Idle, "observe")
        };

        if next != self.state {
            self.state = next;
            self.ticks_in_state = 0;
            self.transitions += 1;
        } else {
            self.ticks_in_state += 1;
        }
        (next, intent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tactical_fsm_adapts_to_hp_range_and_player_habits() {
        let profile = AiProfile::default_skirmisher();
        let mut fsm = TacticalFsm::default();
        let mut rng = SeededRng::from_seed(7);
        let mut tracker = PlayPatternTracker::default();
        for _ in 0..8 {
            tracker.observe("heavy_attack");
        }
        let (st, intent) = fsm.decide(
            &profile,
            &TacticalObservation {
                distance_m: 2.5,
                self_hp_ratio: 0.9,
                self_stamina_ratio: 0.9,
                target_attacking: true,
                ally_count_nearby: 1,
            },
            Some(&tracker),
            &mut rng,
        );
        assert_eq!(st, TacticalState::Strafe);
        assert_eq!(intent, "counter_habit_evade");

        let (low_hp, _) = fsm.decide(
            &profile,
            &TacticalObservation {
                distance_m: 2.5,
                self_hp_ratio: 0.15,
                self_stamina_ratio: 0.9,
                target_attacking: false,
                ally_count_nearby: 0,
            },
            None,
            &mut rng,
        );
        assert_eq!(low_hp, TacticalState::Retreat);
    }
}
