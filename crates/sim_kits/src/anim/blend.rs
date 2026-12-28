//! Crossfade transitions and phase-synchronized 1D/2D blend spaces (`Phase 8-B`).

use crate::anim::clip::{AnimClip, sample_clip_at};
use crate::anim::skeleton::{AnimationPose, SkeletonAsset};
use serde::{Deserialize, Serialize};

/// Smoothstep crossfade timer between two poses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CrossfadeState {
    pub elapsed_sec: f32,
    pub duration_sec: f32,
    pub active: bool,
}

impl CrossfadeState {
    pub fn start(&mut self, duration_sec: f32) {
        self.elapsed_sec = 0.0;
        self.duration_sec = duration_sec.max(1e-4);
        self.active = true;
    }

    pub fn step(&mut self, dt_sec: f32) {
        if !self.active {
            return;
        }
        self.elapsed_sec += dt_sec.max(0.0);
        if self.elapsed_sec >= self.duration_sec {
            self.elapsed_sec = self.duration_sec;
            self.active = false;
        }
    }

    pub fn weight(&self) -> f32 {
        if !self.active && self.duration_sec > 0.0 {
            return 1.0;
        }
        if self.duration_sec <= 1e-6 {
            return 1.0;
        }
        let t = (self.elapsed_sec / self.duration_sec).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    pub fn blend(&self, from: &AnimationPose, to: &AnimationPose) -> AnimationPose {
        from.lerp(to, self.weight())
    }
}

/// Phase-synchronized 1D locomotion blend space (e.g. `speed_mps -> idle / walk / run`).
#[derive(Clone, Debug)]
pub struct BlendSpace1D {
    pub samples: Vec<(f32, AnimClip)>,
}

impl BlendSpace1D {
    pub fn new(mut samples: Vec<(f32, AnimClip)>) -> Self {
        samples.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { samples }
    }

    pub fn sample(
        &self,
        skeleton: &SkeletonAsset,
        param: f32,
        normalized_phase: f32,
    ) -> AnimationPose {
        let Some((first_p, first_c)) = self.samples.first() else {
            return skeleton.rest_pose();
        };
        let phase = normalized_phase.rem_euclid(1.0);
        if self.samples.len() == 1 || param <= *first_p {
            return sample_clip_at(skeleton, first_c, phase * first_c.duration_sec);
        }
        let (last_p, last_c) = &self.samples[self.samples.len() - 1];
        if param >= *last_p {
            return sample_clip_at(skeleton, last_c, phase * last_c.duration_sec);
        }
        for pair in self.samples.windows(2) {
            let (p0, c0) = &pair[0];
            let (p1, c1) = &pair[1];
            if param >= *p0 && param <= *p1 {
                let alpha = ((param - *p0) / (*p1 - *p0).max(1e-6)).clamp(0.0, 1.0);
                let a = sample_clip_at(skeleton, c0, phase * c0.duration_sec);
                let b = sample_clip_at(skeleton, c1, phase * c1.duration_sec);
                return a.lerp(&b, alpha);
            }
        }
        sample_clip_at(skeleton, last_c, phase * last_c.duration_sec)
    }
}

/// Phase-synchronized 2D blend space (e.g. `(strafe_x, forward_z)` directional locomotion).
#[derive(Clone, Debug)]
pub struct BlendSpace2D {
    pub samples: Vec<([f32; 2], AnimClip)>,
}

impl BlendSpace2D {
    pub fn new(samples: Vec<([f32; 2], AnimClip)>) -> Self {
        Self { samples }
    }

    pub fn sample(
        &self,
        skeleton: &SkeletonAsset,
        param_xy: [f32; 2],
        normalized_phase: f32,
    ) -> AnimationPose {
        if self.samples.is_empty() {
            return skeleton.rest_pose();
        }
        let phase = normalized_phase.rem_euclid(1.0);
        let mut weights = Vec::with_capacity(self.samples.len());
        let mut sum_w = 0.0_f32;
        for (i, (pt, clip)) in self.samples.iter().enumerate() {
            let dx = param_xy[0] - pt[0];
            let dy = param_xy[1] - pt[1];
            let d2 = dx * dx + dy * dy;
            if d2 <= 1e-8 {
                return sample_clip_at(skeleton, clip, phase * clip.duration_sec);
            }
            let w = 1.0 / (d2 + 1e-3);
            weights.push((i, w));
            sum_w += w;
        }
        if sum_w <= 1e-6 {
            return skeleton.rest_pose();
        }
        let mut accum_weight = 0.0_f32;
        let mut accum_pose = skeleton.rest_pose();
        for (idx, (sample_i, w)) in weights.into_iter().enumerate() {
            let wn = w / sum_w;
            let clip = &self.samples[sample_i].1;
            let pose = sample_clip_at(skeleton, clip, phase * clip.duration_sec);
            if idx == 0 {
                accum_pose = pose;
                accum_weight = wn;
            } else {
                accum_weight += wn;
                let blend_t = (wn / accum_weight.max(1e-6)).clamp(0.0, 1.0);
                accum_pose = accum_pose.lerp(&pose, blend_t);
            }
        }
        accum_pose
    }
}
