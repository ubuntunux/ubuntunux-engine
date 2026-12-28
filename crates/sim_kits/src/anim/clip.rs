//! Deterministic 60 Hz animation clip sampler and playback cursor (`Phase 8-B`).

use crate::anim::skeleton::{AnimationPose, SkeletonAsset, slerp_shortest_arc};
use core_math::{Quat, UnitQuat, Vec3};
use core_schema::{AnimClipData, AnimEventMarker};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimChannel {
    pub bone_name: String,
    pub times_sec: Vec<f32>,
    pub translations: Vec<[f32; 3]>,
    pub rotations: Vec<[f32; 4]>, // xyzw
    pub scales: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimClip {
    pub clip_id: String,
    pub duration_sec: f32,
    pub fps: f32,
    pub looping: bool,
    pub root_bone: Option<String>,
    pub channels: Vec<AnimChannel>,
    pub markers: Vec<AnimEventMarker>,
}

impl AnimClip {
    pub fn from_schema(dto: &AnimClipData) -> Self {
        let channels = dto
            .channels
            .iter()
            .map(|c| AnimChannel {
                bone_name: c.bone_name.clone(),
                times_sec: c.times_sec.clone(),
                translations: c.translations.clone(),
                rotations: c.rotations_xyzw.clone(),
                scales: c.scales.clone(),
            })
            .collect();
        Self {
            clip_id: dto.clip_id.clone(),
            duration_sec: dto.duration_sec.max(0.0),
            fps: dto.fps.max(1.0),
            looping: dto.looping,
            root_bone: dto.root_bone.clone(),
            channels,
            markers: dto.markers.clone(),
        }
    }
}

fn find_bracket(times: &[f32], t: f32) -> (usize, usize, f32) {
    if times.len() <= 1 || t <= times[0] {
        return (0, 0, 0.0);
    }
    let last = times.len() - 1;
    if t >= times[last] {
        return (last, last, 0.0);
    }
    let i1 = times.partition_point(|&tk| tk <= t).min(last);
    let i0 = i1.saturating_sub(1);
    let dt = (times[i1] - times[i0]).max(1e-6);
    (i0, i1, ((t - times[i0]) / dt).clamp(0.0, 1.0))
}

fn sample_vec3(times: &[f32], vals: &[[f32; 3]], t: f32) -> Option<Vec3> {
    if vals.is_empty() {
        return None;
    }
    if vals.len() == 1 {
        return Some(Vec3::from(vals[0]));
    }
    let (i0, i1, alpha) = find_bracket(times, t);
    let a = Vec3::from(vals[i0.min(vals.len() - 1)]);
    let b = Vec3::from(vals[i1.min(vals.len() - 1)]);
    Some(a + (b - a) * alpha)
}

fn sample_quat(times: &[f32], vals: &[[f32; 4]], t: f32) -> Option<Quat> {
    if vals.is_empty() {
        return None;
    }
    let to_q = |xyzw: [f32; 4]| {
        UnitQuat::try_new(Quat::new(xyzw[3], xyzw[0], xyzw[1], xyzw[2]), 1e-6)
            .unwrap_or_else(UnitQuat::identity)
            .into_inner()
    };
    if vals.len() == 1 {
        return Some(to_q(vals[0]));
    }
    let (i0, i1, alpha) = find_bracket(times, t);
    let qa = to_q(vals[i0.min(vals.len() - 1)]);
    let qb = to_q(vals[i1.min(vals.len() - 1)]);
    Some(slerp_shortest_arc(qa, qb, alpha))
}

/// Normalizes `time_sec` according to `clip.looping` and `clip.duration_sec`.
pub fn wrap_clip_time(time_sec: f32, duration_sec: f32, looping: bool) -> f32 {
    if duration_sec <= 1e-6 {
        return 0.0;
    }
    if looping {
        time_sec.rem_euclid(duration_sec)
    } else {
        time_sec.clamp(0.0, duration_sec)
    }
}

/// Deterministically samples `clip` onto `skeleton` at `time_sec`.
pub fn sample_clip_at(skeleton: &SkeletonAsset, clip: &AnimClip, time_sec: f32) -> AnimationPose {
    let mut pose = skeleton.rest_pose();
    let t = wrap_clip_time(time_sec, clip.duration_sec, clip.looping);
    for ch in &clip.channels {
        let Some(bone_idx) = skeleton.find_bone(&ch.bone_name) else {
            continue;
        };
        if let Some(pos) = sample_vec3(&ch.times_sec, &ch.translations, t) {
            pose.local_transforms[bone_idx].position = pos;
        }
        if let Some(rot) = sample_quat(&ch.times_sec, &ch.rotations, t) {
            pose.local_transforms[bone_idx].rotation = rot;
        }
        if let Some(scale) = sample_vec3(&ch.times_sec, &ch.scales, t) {
            pose.local_transforms[bone_idx].scale = scale;
        }
    }
    pose
}

/// Deterministic playback cursor tracking loop wraps for `root_motion` and `AnimNotify`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimClipPlayer {
    pub clip_time_sec: f32,
    pub prev_time_sec: f32,
    pub speed: f32,
    pub looping: bool,
    pub wrapped_last_tick: bool,
}

impl Default for AnimClipPlayer {
    fn default() -> Self {
        Self {
            clip_time_sec: 0.0,
            prev_time_sec: 0.0,
            speed: 1.0,
            looping: true,
            wrapped_last_tick: false,
        }
    }
}

impl AnimClipPlayer {
    pub fn reset(&mut self, looping: bool) {
        self.clip_time_sec = 0.0;
        self.prev_time_sec = 0.0;
        self.looping = looping;
        self.wrapped_last_tick = false;
    }

    pub fn advance(&mut self, dt_sec: f32, duration_sec: f32) {
        self.prev_time_sec = self.clip_time_sec;
        self.wrapped_last_tick = false;
        if duration_sec <= 1e-6 {
            self.clip_time_sec = 0.0;
            return;
        }
        let next = self.clip_time_sec + dt_sec * self.speed;
        if self.looping {
            if next >= duration_sec {
                self.wrapped_last_tick = true;
            }
            self.clip_time_sec = next.rem_euclid(duration_sec);
        } else {
            self.clip_time_sec = next.clamp(0.0, duration_sec);
        }
    }

    pub fn normalized_phase(&self, duration_sec: f32) -> f32 {
        if duration_sec <= 1e-6 {
            0.0
        } else {
            (self.clip_time_sec / duration_sec).clamp(0.0, 1.0)
        }
    }
}
