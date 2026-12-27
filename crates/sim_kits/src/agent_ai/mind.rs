use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Persistent off-map simulation state for NPCs outside the active combat scene.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OffMapSimState {
    pub home_region_id: String,
    pub threat_level: f32,
    pub turns_unprotected: u32,
    pub alive: bool,
    pub status_tag: String,
}

/// Permanent body scars/wounds imprinted across scene transitions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BodyHistoryState {
    pub scars: Vec<String>,
    pub fatigue_carryover: f32,
}

/// Global persistent NPC memory across scenes (`NpcMind`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NpcMind {
    pub actor_id: String,
    pub offmap: OffMapSimState,
    pub body_history: BodyHistoryState,
    pub active_goals: Vec<String>,
    pub inventory: Vec<String>,
    pub bond: f32,
    pub trust: f32,
}

/// Storylet pacing tone used by `StoryletDirector`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StoryletTone {
    EverydayWarmth,
    Friction,
    Milestone,
    Crisis,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StoryletBeat {
    pub id: String,
    pub tone: StoryletTone,
    pub is_ambient_handoff: bool,
    pub released_actor_keys: BTreeSet<String>,
    pub control_mode_locked: bool,
}

/// Tension-balanced `StoryletDirector` preventing monotonous or unceasingly grim pacing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StoryletDirector {
    pub active_beat: Option<StoryletBeat>,
    pub recent_tones: Vec<StoryletTone>,
}

impl StoryletDirector {
    pub fn choose_next_tone(&self, danger_ratio: f32, milestone_ready: bool) -> StoryletTone {
        if milestone_ready {
            return StoryletTone::Milestone;
        }
        let consecutive_crisis = self
            .recent_tones
            .iter()
            .rev()
            .take(2)
            .all(|t| *t == StoryletTone::Crisis);
        if danger_ratio >= 0.7 && !consecutive_crisis {
            StoryletTone::Crisis
        } else if danger_ratio >= 0.4 {
            StoryletTone::Friction
        } else {
            StoryletTone::EverydayWarmth
        }
    }

    pub fn trigger(&mut self, beat: StoryletBeat) {
        self.recent_tones.push(beat.tone);
        if self.recent_tones.len() > 16 {
            self.recent_tones.remove(0);
        }
        self.active_beat = Some(beat);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BubbleKind {
    #[default]
    None,
    RequestQuestion, // `?`
    InviteExclaim,   // `!`
}

/// Non-verbal somatic layer: FOV gaze (`115°/s`), split face, upper-body expression, deduplicated `?`/`!` bubble.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SomaticState {
    pub gaze_yaw_rad: f32,
    pub face_expression: String,
    pub upper_body_pose: String,
    pub bubble: BubbleKind,
    pub bubble_cooldown_sec: f32,
}

impl SomaticState {
    pub fn update_gaze(&mut self, target_yaw_rad: f32, dt_sec: f32) {
        let max_step = 115.0_f32.to_radians() * dt_sec.max(0.0);
        let mut diff = target_yaw_rad - self.gaze_yaw_rad;
        while diff > std::f32::consts::PI {
            diff -= std::f32::consts::TAU;
        }
        while diff < -std::f32::consts::PI {
            diff += std::f32::consts::TAU;
        }
        // Rear hemisphere damping.
        let damped = if diff.abs() > std::f32::consts::FRAC_PI_2 {
            diff * 0.35
        } else {
            diff
        };
        self.gaze_yaw_rad += damped.clamp(-max_step, max_step);
    }

    pub fn try_show_bubble(&mut self, kind: BubbleKind, cooldown_sec: f32) -> bool {
        if self.bubble_cooldown_sec > 0.0 || self.bubble == kind {
            return false;
        }
        self.bubble = kind;
        self.bubble_cooldown_sec = cooldown_sec.max(0.5);
        true
    }

    pub fn tick(&mut self, dt_sec: f32) {
        self.bubble_cooldown_sec = (self.bubble_cooldown_sec - dt_sec.max(0.0)).max(0.0);
        if self.bubble_cooldown_sec == 0.0 {
            self.bubble = BubbleKind::None;
        }
    }
}
