//! Scenario timeline / track playback with `ControlMode` isolation and multi-actor
//! synchronized coop action slot handover state machine (`Phase 2-B`).

use core_ids::EntityId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    #[default]
    Gameplay,
    #[serde(alias = "cinematic_locked")]
    ScenarioCutscene,
    CoopSynced,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TimelineEvent {
    pub tick: u64,
    pub track_id: String,
    pub cue: String,
    pub payload: serde_json::Value,
}

/// Deterministic timeline scheduler isolating player input under `ControlMode`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioTimeline {
    pub id: String,
    pub duration_ticks: u64,
    pub current_tick: u64,
    pub active: bool,
    pub control_mode: ControlMode,
    pub events: Vec<TimelineEvent>,
}

impl ScenarioTimeline {
    pub fn start(&mut self) {
        self.current_tick = 0;
        self.active = true;
        self.control_mode = ControlMode::ScenarioCutscene;
    }

    pub fn step(&mut self) -> Vec<TimelineEvent> {
        if !self.active {
            return Vec::new();
        }
        let fired: Vec<TimelineEvent> = self
            .events
            .iter()
            .filter(|e| e.tick == self.current_tick)
            .cloned()
            .collect();
        self.current_tick += 1;
        if self.current_tick >= self.duration_ticks {
            self.active = false;
            self.control_mode = ControlMode::Gameplay;
        }
        fired
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoopPhase {
    Idle,
    WaitingForPartner,
    Synchronized,
    Handover,
}

/// Multi-actor synchronized action slot with clean pose handover (`Phase 2-B`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CoopActionSlot {
    pub action_id: String,
    pub required_participants: usize,
    pub participants: BTreeMap<String, EntityId>,
    pub phase: Option<CoopPhase>,
    pub remaining_ticks: u32,
}

impl CoopActionSlot {
    pub fn new(action_id: impl Into<String>, required_participants: usize) -> Self {
        Self {
            action_id: action_id.into(),
            required_participants: required_participants.max(2),
            participants: BTreeMap::new(),
            phase: Some(CoopPhase::Idle),
            remaining_ticks: 0,
        }
    }

    pub fn join(
        &mut self,
        role: impl Into<String>,
        entity: EntityId,
        duration_ticks: u32,
    ) -> CoopPhase {
        self.participants.insert(role.into(), entity);
        let next = if self.participants.len() >= self.required_participants {
            self.remaining_ticks = duration_ticks;
            CoopPhase::Synchronized
        } else {
            CoopPhase::WaitingForPartner
        };
        self.phase = Some(next);
        next
    }

    pub fn tick(&mut self) -> CoopPhase {
        let cur = self.phase.unwrap_or(CoopPhase::Idle);
        let next = match cur {
            CoopPhase::Synchronized => {
                self.remaining_ticks = self.remaining_ticks.saturating_sub(1);
                if self.remaining_ticks == 0 {
                    CoopPhase::Handover
                } else {
                    CoopPhase::Synchronized
                }
            }
            CoopPhase::Handover => {
                self.participants.clear();
                CoopPhase::Idle
            }
            other => other,
        };
        self.phase = Some(next);
        next
    }
}

fn default_scenario_fps() -> f32 {
    60.0
}
fn default_fov_deg() -> f32 {
    50.0
}
fn default_true() -> bool {
    true
}

/// Time-bounded `ControlMode` lock track emitted by `blender_addon_v2/export_scenario.py`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ControlModeLockTrack {
    pub start_sec: f32,
    pub end_sec: f32,
    pub mode: ControlMode,
    #[serde(default = "default_true")]
    pub block_player_input: bool,
}

/// Camera track keyframe supporting Catmull-Rom spline interpolation and hard cuts (`Phase 9-C`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CameraTrackKey {
    pub time_sec: f32,
    #[serde(alias = "pos")]
    pub position: [f32; 3],
    pub target: [f32; 3],
    #[serde(default = "default_fov_deg")]
    pub fov_deg: f32,
    #[serde(default)]
    pub is_cut: bool,
}

/// Actor transform/animation keyframe along a `.scenario` track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActorTrackKey {
    pub time_sec: f32,
    pub position: [f32; 3],
    #[serde(default)]
    pub yaw_rad: f32,
    #[serde(default)]
    pub anim_clip: Option<String>,
}

/// Named actor track inside a schema v2 `.scenario` file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActorTrack {
    pub actor_id: String,
    #[serde(default)]
    pub keys: Vec<ActorTrackKey>,
    #[serde(default)]
    pub time_sec: Option<f32>,
    #[serde(default)]
    pub action: Option<String>,
}

/// Discrete event cue emitted once when playback crosses `time_sec`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioCue {
    pub time_sec: f32,
    #[serde(default, alias = "kind")]
    pub name: String,
    #[serde(default, alias = "ref")]
    pub payload: serde_json::Value,
}

/// Schema v2 `.scenario` JSON container matching `blender_addon_v2/export_scenario.py`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioAsset {
    #[serde(default)]
    pub schema_version: u32,
    pub scenario_id: String,
    #[serde(default = "default_scenario_fps")]
    pub fps: f32,
    pub duration_sec: f32,
    #[serde(default)]
    pub control_mode_locks: Vec<ControlModeLockTrack>,
    #[serde(default)]
    pub camera_track: Vec<CameraTrackKey>,
    #[serde(default)]
    pub actor_tracks: Vec<ActorTrack>,
    #[serde(default)]
    pub cues: Vec<ScenarioCue>,
}

pub fn parse_scenario_json(bytes: &[u8]) -> Result<ScenarioAsset, serde_json::Error> {
    serde_json::from_slice(bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioCameraPose {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub fov_deg: f32,
    pub is_cut: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioActorPose {
    pub actor_id: String,
    pub position: [f32; 3],
    pub yaw_rad: f32,
    pub anim_clip: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScenarioStepOutput {
    pub time_sec: f32,
    pub active: bool,
    pub control_mode: ControlMode,
    pub player_input_blocked: bool,
    pub handed_over_to_gameplay: bool,
    pub camera: Option<ScenarioCameraPose>,
    pub actors: Vec<ScenarioActorPose>,
    pub fired_cues: Vec<ScenarioCue>,
}

fn catmull_rom_f32(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

fn catmull_rom_v3(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], t: f32) -> [f32; 3] {
    [
        catmull_rom_f32(p0[0], p1[0], p2[0], p3[0], t),
        catmull_rom_f32(p0[1], p1[1], p2[1], p3[1], t),
        catmull_rom_f32(p0[2], p1[2], p2[2], p3[2], t),
    ]
}

fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    let mut diff = (b - a) % std::f32::consts::TAU;
    if diff > std::f32::consts::PI {
        diff -= std::f32::consts::TAU;
    } else if diff < -std::f32::consts::PI {
        diff += std::f32::consts::TAU;
    }
    a + diff * t
}

fn sample_camera_track(keys: &[CameraTrackKey], time_sec: f32) -> Option<ScenarioCameraPose> {
    let n = keys.len();
    if n == 0 {
        return None;
    }
    if n == 1 || time_sec <= keys[0].time_sec {
        let k = &keys[0];
        return Some(ScenarioCameraPose {
            position: k.position,
            target: k.target,
            fov_deg: k.fov_deg,
            is_cut: k.is_cut,
        });
    }
    if time_sec >= keys[n - 1].time_sec {
        let k = &keys[n - 1];
        return Some(ScenarioCameraPose {
            position: k.position,
            target: k.target,
            fov_deg: k.fov_deg,
            is_cut: k.is_cut,
        });
    }
    let idx = keys
        .partition_point(|k| k.time_sec <= time_sec)
        .saturating_sub(1);
    let k1 = &keys[idx];
    let k2 = &keys[idx + 1];
    if k2.is_cut {
        return Some(ScenarioCameraPose {
            position: k1.position,
            target: k1.target,
            fov_deg: k1.fov_deg,
            is_cut: true,
        });
    }
    let k0 = &keys[idx.saturating_sub(1)];
    let k3 = &keys[(idx + 2).min(n - 1)];
    let span = (k2.time_sec - k1.time_sec).max(1e-5);
    let t = ((time_sec - k1.time_sec) / span).clamp(0.0, 1.0);
    Some(ScenarioCameraPose {
        position: catmull_rom_v3(k0.position, k1.position, k2.position, k3.position, t),
        target: catmull_rom_v3(k0.target, k1.target, k2.target, k3.target, t),
        fov_deg: k1.fov_deg + (k2.fov_deg - k1.fov_deg) * t,
        is_cut: false,
    })
}

fn sample_actor_track(track: &ActorTrack, time_sec: f32) -> Option<ScenarioActorPose> {
    let n = track.keys.len();
    if n == 0 {
        return None;
    }
    if n == 1 || time_sec <= track.keys[0].time_sec {
        let k = &track.keys[0];
        return Some(ScenarioActorPose {
            actor_id: track.actor_id.clone(),
            position: k.position,
            yaw_rad: k.yaw_rad,
            anim_clip: k.anim_clip.clone(),
        });
    }
    if time_sec >= track.keys[n - 1].time_sec {
        let k = &track.keys[n - 1];
        return Some(ScenarioActorPose {
            actor_id: track.actor_id.clone(),
            position: k.position,
            yaw_rad: k.yaw_rad,
            anim_clip: k.anim_clip.clone(),
        });
    }
    let idx = track
        .keys
        .partition_point(|k| k.time_sec <= time_sec)
        .saturating_sub(1);
    let a = &track.keys[idx];
    let b = &track.keys[idx + 1];
    let span = (b.time_sec - a.time_sec).max(1e-5);
    let t = ((time_sec - a.time_sec) / span).clamp(0.0, 1.0);
    Some(ScenarioActorPose {
        actor_id: track.actor_id.clone(),
        position: [
            a.position[0] + (b.position[0] - a.position[0]) * t,
            a.position[1] + (b.position[1] - a.position[1]) * t,
            a.position[2] + (b.position[2] - a.position[2]) * t,
        ],
        yaw_rad: lerp_angle(a.yaw_rad, b.yaw_rad, t),
        anim_clip: a.anim_clip.clone().or_else(|| b.anim_clip.clone()),
    })
}

/// Deterministic `.scenario` cutscene runner with `ControlMode` isolation & handover (`Phase 9-C`).
#[derive(Clone, Debug)]
pub struct ScenarioPlayer {
    asset: ScenarioAsset,
    time_sec: f32,
    active: bool,
    control_mode: ControlMode,
    fired_cues: Vec<bool>,
}

impl ScenarioPlayer {
    pub fn start(mut asset: ScenarioAsset) -> Self {
        asset
            .camera_track
            .sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
        for tr in &mut asset.actor_tracks {
            tr.keys.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
        }
        asset.cues.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
        let cue_count = asset.cues.len();
        Self {
            asset,
            time_sec: 0.0,
            active: true,
            control_mode: ControlMode::ScenarioCutscene,
            fired_cues: vec![false; cue_count],
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn control_mode(&self) -> ControlMode {
        self.control_mode
    }

    pub fn skip(&mut self) -> ScenarioStepOutput {
        self.active = false;
        self.time_sec = self.asset.duration_sec.max(0.0);
        self.control_mode = ControlMode::Gameplay;
        self.fired_cues.fill(true);
        ScenarioStepOutput {
            time_sec: self.time_sec,
            active: false,
            control_mode: ControlMode::Gameplay,
            player_input_blocked: false,
            handed_over_to_gameplay: true,
            camera: None,
            actors: Vec::new(),
            fired_cues: Vec::new(),
        }
    }

    pub fn step(&mut self, dt_sec: f32) -> ScenarioStepOutput {
        if !self.active {
            return ScenarioStepOutput {
                time_sec: self.time_sec,
                active: false,
                control_mode: ControlMode::Gameplay,
                player_input_blocked: false,
                handed_over_to_gameplay: false,
                camera: None,
                actors: Vec::new(),
                fired_cues: Vec::new(),
            };
        }
        let t = self.time_sec;
        let mut fired_cues = Vec::new();
        for (i, cue) in self.asset.cues.iter().enumerate() {
            if !self.fired_cues[i] && t >= cue.time_sec {
                self.fired_cues[i] = true;
                fired_cues.push(cue.clone());
            }
        }
        let mut mode = ControlMode::ScenarioCutscene;
        let mut blocked = true;
        for lock in &self.asset.control_mode_locks {
            if t >= lock.start_sec && t <= lock.end_sec {
                mode = lock.mode;
                blocked = lock.block_player_input;
                break;
            }
        }
        let camera = sample_camera_track(&self.asset.camera_track, t);
        let actors = self
            .asset
            .actor_tracks
            .iter()
            .filter_map(|tr| sample_actor_track(tr, t))
            .collect();

        self.time_sec += dt_sec.max(0.0);
        let mut handed_over = false;
        if self.time_sec >= self.asset.duration_sec.max(0.0) {
            self.active = false;
            mode = ControlMode::Gameplay;
            blocked = false;
            handed_over = true;
        }
        self.control_mode = mode;
        ScenarioStepOutput {
            time_sec: t,
            active: self.active,
            control_mode: mode,
            player_input_blocked: blocked,
            handed_over_to_gameplay: handed_over,
            camera,
            actors,
            fired_cues,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_player_spline_cut_cues_and_handover() {
        let json = br#"{
            "schema_version": 2,
            "scenario_id": "boss_intro",
            "fps": 60.0,
            "duration_sec": 1.0,
            "control_mode_locks": [
                { "start_sec": 0.0, "end_sec": 0.99, "mode": "scenario_cutscene", "block_player_input": true }
            ],
            "camera_track": [
                { "time_sec": 0.0, "position": [0.0, 2.0, -10.0], "target": [0.0, 1.0, 0.0], "fov_deg": 55.0 },
                { "time_sec": 0.5, "position": [3.0, 3.0, -6.0], "target": [0.0, 1.5, 0.0], "fov_deg": 45.0 },
                { "time_sec": 0.8, "position": [-4.0, 2.5, -4.0], "target": [0.0, 1.2, 0.0], "fov_deg": 40.0, "is_cut": true },
                { "time_sec": 1.0, "position": [-2.0, 2.0, -5.0], "target": [0.0, 1.2, 0.0], "fov_deg": 48.0 }
            ],
            "actor_tracks": [
                {
                    "actor_id": "hero",
                    "keys": [
                        { "time_sec": 0.0, "position": [0.0, 0.0, -2.0], "yaw_rad": 0.0, "anim_clip": "idle" },
                        { "time_sec": 1.0, "position": [0.0, 0.0, 2.0], "yaw_rad": 1.5, "anim_clip": "walk" }
                    ]
                }
            ],
            "cues": [
                { "time_sec": 0.25, "name": "roar_sfx" },
                { "time_sec": 0.75, "name": "title_card" }
            ]
        }"#;
        let asset = parse_scenario_json(json).expect("valid v2 scenario");
        let mut player = ScenarioPlayer::start(asset);
        let mut cues = 0usize;
        let mut saw_cut = false;
        let mut handed_over = false;
        for _ in 0..70 {
            let out = player.step(1.0 / 60.0);
            cues += out.fired_cues.len();
            if out.camera.is_some_and(|c| c.is_cut) {
                saw_cut = true;
            }
            if out.handed_over_to_gameplay {
                handed_over = true;
                assert_eq!(out.control_mode, ControlMode::Gameplay);
                assert!(!out.player_input_blocked);
                break;
            }
            assert!(out.player_input_blocked);
        }
        assert_eq!(cues, 2);
        assert!(saw_cut);
        assert!(handed_over);
    }
}
