//! Generic third-person `CameraRig`: orbit, soft/hard lock-on framing, deterministic trauma
//! shake, and `_camera_collision` BVH sweep (`Phase 9-A`).

use crate::motor::SpringArmCamera;
use crate::spatial_bvh::CollisionBvh;
use core_math::{SeededRng, Vec3, normalized_diff_radian, safe_normalize};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CameraLockMode {
    #[default]
    FreeOrbit,
    SoftLock,
    HardLock,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CameraRigConfig {
    pub arm_length: f32,
    pub min_length: f32,
    pub pitch_min_rad: f32,
    pub pitch_max_rad: f32,
    pub orbit_smooth_hz: f32,
    pub lock_blend_hz: f32,
    pub shake_decay_hz: f32,
    pub max_shake_offset_m: f32,
    pub max_shake_roll_rad: f32,
    pub ceiling_y_clamp: Option<f32>,
}

impl Default for CameraRigConfig {
    fn default() -> Self {
        Self {
            arm_length: 6.0,
            min_length: 1.0,
            pitch_min_rad: -0.65,
            pitch_max_rad: 0.95,
            orbit_smooth_hz: 12.0,
            lock_blend_hz: 10.0,
            shake_decay_hz: 2.2,
            max_shake_offset_m: 0.35,
            max_shake_roll_rad: 0.06,
            ceiling_y_clamp: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraRigOutput {
    pub position: Vec3,
    pub target: Vec3,
    pub roll_rad: f32,
    pub collision_clamped: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct CameraRigState {
    pub yaw_rad: f32,
    pub pitch_rad: f32,
    pub trauma: f32,
    pub lock_mode: CameraLockMode,
    pub lock_target: Option<Vec3>,
    pub config: CameraRigConfig,
}

impl CameraRigState {
    pub fn new(config: CameraRigConfig) -> Self {
        Self {
            yaw_rad: 0.0,
            pitch_rad: 0.25,
            trauma: 0.0,
            lock_mode: CameraLockMode::FreeOrbit,
            lock_target: None,
            config,
        }
    }

    pub fn add_trauma(&mut self, delta: f32) {
        self.trauma = (self.trauma + delta.max(0.0)).clamp(0.0, 1.0);
    }

    pub fn set_lock(&mut self, mode: CameraLockMode, target: Option<Vec3>) {
        self.lock_mode = if target.is_some() {
            mode
        } else {
            CameraLockMode::FreeOrbit
        };
        self.lock_target = target;
    }

    pub fn step(
        &mut self,
        pivot: Vec3,
        orbit_delta_xy: [f32; 2],
        bvh: &CollisionBvh,
        rng: &mut SeededRng,
        dt: f32,
    ) -> CameraRigOutput {
        self.yaw_rad += orbit_delta_xy[0];
        self.pitch_rad = (self.pitch_rad + orbit_delta_xy[1])
            .clamp(self.config.pitch_min_rad, self.config.pitch_max_rad);

        let mut look_target = pivot;
        if let Some(target) = self.lock_target {
            let to_t = target - pivot;
            let horiz = (to_t.x * to_t.x + to_t.z * to_t.z).sqrt();
            if horiz > 1e-4 {
                let target_yaw = to_t.x.atan2(to_t.z);
                let target_pitch = (-to_t.y)
                    .atan2(horiz)
                    .clamp(self.config.pitch_min_rad, self.config.pitch_max_rad);
                let rate = match self.lock_mode {
                    CameraLockMode::HardLock => {
                        (1.0 - (-self.config.lock_blend_hz * dt).exp()).clamp(0.0, 1.0)
                    }
                    CameraLockMode::SoftLock => {
                        (1.0 - (-self.config.lock_blend_hz * 0.35 * dt).exp()).clamp(0.0, 1.0)
                    }
                    CameraLockMode::FreeOrbit => 0.0,
                };
                self.yaw_rad += normalized_diff_radian(self.yaw_rad, target_yaw) * rate;
                self.pitch_rad += (target_pitch - self.pitch_rad) * rate;
                look_target = pivot
                    + (target - pivot)
                        * if self.lock_mode == CameraLockMode::HardLock {
                            0.45
                        } else {
                            0.2
                        };
            }
        }

        let (sp, cp) = self.pitch_rad.sin_cos();
        let (sy, cy) = self.yaw_rad.sin_cos();
        let back_dir = safe_normalize(&Vec3::new(-sy * cp, sp, -cy * cp));
        let arm = SpringArmCamera {
            arm_length: self.config.arm_length,
            min_length: self.config.min_length,
            ceiling_y_clamp: self.config.ceiling_y_clamp,
        };
        let mut cam_pos = arm.resolve_position(pivot, back_dir, bvh);
        let dist = (cam_pos - pivot).magnitude();
        let collision_clamped = dist + 0.05 < self.config.arm_length;

        let shake_amp = self.trauma * self.trauma;
        let mut roll_rad = 0.0_f32;
        if shake_amp > 1e-5 {
            cam_pos.x += (rng.next_f32() * 2.0 - 1.0) * self.config.max_shake_offset_m * shake_amp;
            cam_pos.y += (rng.next_f32() * 2.0 - 1.0) * self.config.max_shake_offset_m * shake_amp;
            roll_rad = (rng.next_f32() * 2.0 - 1.0) * self.config.max_shake_roll_rad * shake_amp;
        }
        self.trauma = (self.trauma - self.config.shake_decay_hz * dt).max(0.0);

        CameraRigOutput {
            position: cam_pos,
            target: look_target,
            roll_rad,
            collision_clamped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial_bvh::LAYER_CAMERA_COLLISION;
    use core_ids::EntityId;
    use core_math::Aabb;

    #[test]
    fn camera_rig_locks_shakes_and_respects_camera_collision() {
        let mut bvh = CollisionBvh::new();
        bvh.insert(
            EntityId::new(1, 1),
            Aabb::new(Vec3::new(-3.0, 0.0, -3.0), Vec3::new(3.0, 4.0, -2.0)),
            LAYER_CAMERA_COLLISION,
        );
        bvh.rebuild_sah();
        let mut rig = CameraRigState::new(CameraRigConfig::default());
        rig.set_lock(CameraLockMode::HardLock, Some(Vec3::new(0.0, 1.2, 8.0)));
        rig.add_trauma(0.8);
        let mut rng = SeededRng::from_seed(42);
        let out = rig.step(
            Vec3::new(0.0, 1.5, 0.0),
            [0.0, 0.0],
            &bvh,
            &mut rng,
            1.0 / 60.0,
        );
        assert!(out.collision_clamped);
        assert!(out.roll_rad.abs() > 0.0);
        assert!(rig.trauma < 0.8);
    }
}
