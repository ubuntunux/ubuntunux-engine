//! AI self-playtesting, game-feel telemetry (`LocomotionFeelReport`, `ImpactSyncReport`),
//! and frustration/pacing proxy reports (`PersonaPlaytestBot`, `FunProxyReport`) (`ADR-011`).

use core_schema::Diagnostic;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Quantitative locomotion responsiveness and motion quality report (`ADR-011`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LocomotionFeelReport {
    pub input_to_velocity_latency_ticks: u32,
    pub coyote_triggers: u32,
    pub input_buffer_triggers: u32,
    pub max_jerk_mps3: f32,
    pub foot_skate_cm_per_sec: f32,
    pub max_camera_angular_vel_deg_s: f32,
    pub camera_spike_count: u32,
    pub diagnostics: Vec<Diagnostic>,
}

/// Single combat hit timing sample checking multi-sensory synchronization.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ImpactSyncSample {
    pub hit_tick: u64,
    pub hitstop_tick: u64,
    pub audio_transient_tick: u64,
    pub vfx_spawn_tick: u64,
    pub impulse_tick: u64,
}

/// Verifies hit <-> hitstop <-> sound <-> VFX <-> impulse sync within `±2 ticks (±33.3ms @ 60Hz)`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ImpactSyncReport {
    pub samples_checked: usize,
    pub max_offset_ticks: u64,
    pub max_offset_ms: f32,
    pub all_within_33ms: bool,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn evaluate_impact_sync(samples: &[ImpactSyncSample], fixed_dt_sec: f32) -> ImpactSyncReport {
    let mut max_offset = 0u64;
    for s in samples {
        for other in [
            s.hitstop_tick,
            s.audio_transient_tick,
            s.vfx_spawn_tick,
            s.impulse_tick,
        ] {
            max_offset = max_offset.max(other.abs_diff(s.hit_tick));
        }
    }
    let max_offset_ms = max_offset as f32 * fixed_dt_sec * 1000.0;
    let all_within_33ms = max_offset_ms <= 33.4;
    let mut diagnostics = Vec::new();
    if !all_within_33ms {
        diagnostics.push(Diagnostic::warning(
            "IMPACT_SYNC_DRIFT",
            "playtest_eval/impact_sync",
            format!(
                "hit sync offset {max_offset_ms:.1}ms ({max_offset} ticks) exceeds 33.3ms budget"
            ),
            "Align hitstop, audio trigger, VFX spawn, and knockback impulse to the hit tick.",
        ));
    }
    ImpactSyncReport {
        samples_checked: samples.len(),
        max_offset_ticks: max_offset,
        max_offset_ms,
        all_within_33ms,
        diagnostics,
    }
}

/// 4 distinct no-cheat playtest bot archetypes (`ADR-011`).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PersonaKind {
    Novice,
    Aggressive,
    Explorer,
    Optimizer,
}

impl PersonaKind {
    pub const ALL: [Self; 4] = [
        Self::Novice,
        Self::Aggressive,
        Self::Explorer,
        Self::Optimizer,
    ];
}

/// Sensory snapshot passed to a no-cheat [`PersonaPlaytestBot`].
#[derive(Clone, Copy, Debug)]
pub struct BotSensorState {
    pub distance_to_enemy_m: f32,
    pub enemy_winding_up: bool,
    pub player_hp_ratio: f32,
    pub player_stamina_ratio: f32,
    pub enemy_poise_ratio: f32,
    pub tick: u64,
}

/// Discrete combat action chosen purely from sensory input (no hidden cheats).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotAction {
    Approach,
    Strafe,
    LightAttack,
    HeavyAttack,
    Dodge,
    Guard,
    Retreat,
}

#[derive(Clone, Copy, Debug)]
pub struct PersonaPlaytestBot {
    pub persona: PersonaKind,
}

impl PersonaPlaytestBot {
    pub fn choose_action(&self, s: &BotSensorState, reach_m: f32) -> BotAction {
        match self.persona {
            PersonaKind::Novice => {
                if s.distance_to_enemy_m > reach_m * 0.9 {
                    BotAction::Approach
                } else if s.enemy_winding_up && s.tick.is_multiple_of(3) {
                    BotAction::Guard
                } else if s.player_stamina_ratio > 0.35 && s.tick.is_multiple_of(7) {
                    BotAction::LightAttack
                } else {
                    BotAction::Strafe
                }
            }
            PersonaKind::Aggressive => {
                if s.distance_to_enemy_m > reach_m * 0.92 {
                    BotAction::Approach
                } else if s.enemy_winding_up && s.player_hp_ratio < 0.35 {
                    BotAction::Dodge
                } else if s.player_stamina_ratio > 0.5 && s.tick.is_multiple_of(5) {
                    BotAction::HeavyAttack
                } else if s.player_stamina_ratio > 0.25 {
                    BotAction::LightAttack
                } else {
                    BotAction::Strafe
                }
            }
            PersonaKind::Explorer => {
                if s.distance_to_enemy_m > reach_m * 1.4 {
                    BotAction::Approach
                } else if s.enemy_winding_up {
                    BotAction::Dodge
                } else if s.tick % 9 < 3 {
                    BotAction::Strafe
                } else if s.tick.is_multiple_of(11) {
                    BotAction::Retreat
                } else if s.player_stamina_ratio > 0.3 {
                    BotAction::LightAttack
                } else {
                    BotAction::Guard
                }
            }
            PersonaKind::Optimizer => {
                if s.enemy_winding_up && s.distance_to_enemy_m <= reach_m * 1.25 {
                    if s.player_stamina_ratio > 0.3 {
                        BotAction::Dodge
                    } else {
                        BotAction::Guard
                    }
                } else if s.distance_to_enemy_m > reach_m * 0.9 {
                    BotAction::Approach
                } else if s.enemy_poise_ratio <= 0.45 && s.player_stamina_ratio > 0.35 {
                    BotAction::HeavyAttack
                } else if s.player_stamina_ratio > 0.22 {
                    BotAction::LightAttack
                } else {
                    BotAction::Guard
                }
            }
        }
    }
}

/// Fun / pacing / frustration proxy report computed from a bot or player run (`ADR-011`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FunProxyReport {
    pub persona: String,
    pub action_counts: BTreeMap<String, u32>,
    pub action_entropy_bits: f32,
    pub dominant_action_share: f32,
    pub dominant_strategy_warning: bool,
    pub tension_wave: Vec<f32>,
    pub offscreen_hit_rate: f32,
    pub max_stunlock_ticks: u32,
    pub dead_walk_sec: f32,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn build_fun_proxy_report(
    persona: PersonaKind,
    action_counts: BTreeMap<String, u32>,
    tension_wave: Vec<f32>,
    offscreen_hit_rate: f32,
    max_stunlock_ticks: u32,
    dead_walk_sec: f32,
) -> FunProxyReport {
    let total: u32 = action_counts.values().sum();
    let mut entropy = 0.0_f32;
    let mut max_share = 0.0_f32;
    if total > 0 {
        for &c in action_counts.values() {
            if c == 0 {
                continue;
            }
            let p = c as f32 / total as f32;
            entropy -= p * p.log2();
            max_share = max_share.max(p);
        }
    }
    let dominant_warning = total >= 10 && max_share >= 0.80;
    let mut diagnostics = Vec::new();
    if dominant_warning {
        diagnostics.push(Diagnostic::warning(
            "FUN_DOMINANT_STRATEGY",
            "playtest_eval/fun_proxy",
            format!("single action dominates {:.1}% (>= 80%)", max_share * 100.0),
            "Adjust stamina costs, counter-play windows, or poise rewards to diversify choices.",
        ));
    }
    if offscreen_hit_rate > 0.15 {
        diagnostics.push(Diagnostic::warning(
            "FUN_OFFSCREEN_HITS",
            "playtest_eval/fun_proxy",
            format!(
                "offscreen hit rate {:.1}% exceeds 15%",
                offscreen_hit_rate * 100.0
            ),
            "Add audio telegraph cues or widen lock-on camera framing.",
        ));
    }
    if max_stunlock_ticks > 45 {
        diagnostics.push(Diagnostic::warning(
            "FUN_STUNLOCK_RISK",
            "playtest_eval/fun_proxy",
            format!("max continuous stunlock {max_stunlock_ticks} ticks (> 0.75s)"),
            "Add post-hitstun poise immunity window.",
        ));
    }
    FunProxyReport {
        persona: format!("{persona:?}").to_lowercase(),
        action_counts,
        action_entropy_bits: entropy,
        dominant_action_share: max_share,
        dominant_strategy_warning: dominant_warning,
        tension_wave,
        offscreen_hit_rate,
        max_stunlock_ticks,
        dead_walk_sec,
        diagnostics,
    }
}
