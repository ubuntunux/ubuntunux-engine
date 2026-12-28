//! Controller <-> Pawn separation, 6-DoF quaternion rotation integrator (gimbal-lock free),
//! ground/jump (coyote + buffer)/swim/flight locomotion strategies, and `_camera_collision`
//! spring-arm camera rig (`ADR-008`, `ADR-009`).

pub use crate::motor_kinematic::{
    KinematicCharacterMotor, KinematicMotorConfig, KinematicMotorInput, KinematicMotorStepReport,
    separate_actor_capsules,
};
use crate::spatial::{CollisionBvh, HeightField, LAYER_CAMERA_COLLISION};
use core_ids::EntityId;
use core_math::{Vec3, safe_normalize};
use nalgebra::UnitQuaternion;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sim_world::BehaviorRegistry;

/// Decoupled controller binding (`PlayerId -> Pawn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayerController {
    pub player_id: u32,
    pub pawn: EntityId,
}

/// Runtime-swappable locomotion mode (`BehaviorRegistry`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LocomotionMode {
    #[default]
    Ground,
    Swim,
    Flight6DoF,
}

/// Gimbal-lock-free 6-DoF state integrated strictly via unit quaternions.
#[derive(Clone, Copy, Debug)]
pub struct SixDoFState {
    pub position: Vec3,
    pub orientation: UnitQuaternion<f32>,
    pub velocity: Vec3,
}

impl Default for SixDoFState {
    fn default() -> Self {
        Self {
            position: Vec3::zeros(),
            orientation: UnitQuaternion::identity(),
            velocity: Vec3::zeros(),
        }
    }
}

impl SixDoFState {
    /// Integrates local pitch/yaw/roll rates (radians/sec) with zero gimbal lock even at ±90° pitch.
    pub fn integrate_attitude(&mut self, pitch_rate: f32, yaw_rate: f32, roll_rate: f32, dt: f32) {
        let dp = UnitQuaternion::from_axis_angle(&nalgebra::Vector3::x_axis(), pitch_rate * dt);
        let dy = UnitQuaternion::from_axis_angle(&nalgebra::Vector3::y_axis(), yaw_rate * dt);
        let dr = UnitQuaternion::from_axis_angle(&nalgebra::Vector3::z_axis(), roll_rate * dt);
        self.orientation = self.orientation * dy * dp * dr;
    }

    pub fn forward(&self) -> Vec3 {
        self.orientation.transform_vector(&Vec3::new(0.0, 0.0, 1.0))
    }

    /// Aerodynamic flight step with thrust, lift, and quadratic drag.
    pub fn step_flight(&mut self, throttle: f32, drag_coeff: f32, dt: f32) {
        let fwd = self.forward();
        let thrust = fwd * (throttle.clamp(0.0, 1.0) * 28.0);
        let speed = self.velocity.magnitude();
        let drag = -self.velocity * (drag_coeff * speed);
        let gravity = Vec3::new(0.0, -9.81, 0.0);
        let lift = Vec3::new(0.0, (speed * 0.65).min(9.81), 0.0);
        self.velocity += (thrust + drag + gravity + lift) * dt;
        self.position += self.velocity * dt;
    }
}

/// Ground locomotion state supporting coyote time and jump input buffering.
#[derive(Clone, Copy, Debug, Default)]
pub struct CharacterMotorState {
    pub position: Vec3,
    pub velocity: Vec3,
    pub grounded: bool,
    pub coyote_timer_sec: f32,
    pub jump_buffer_sec: f32,
    pub coyote_triggers: u32,
    pub input_buffer_triggers: u32,
}

impl CharacterMotorState {
    pub fn step_with_registry(
        &mut self,
        actor_key: &str,
        registry: &BehaviorRegistry,
        move_xz: [f32; 2],
        jump_pressed: bool,
        hf: &HeightField,
        dt: f32,
    ) {
        let mode = match registry.strategy("locomotion", actor_key) {
            Some("swim") => LocomotionMode::Swim,
            Some("flight") => LocomotionMode::Flight6DoF,
            _ => LocomotionMode::Ground,
        };
        let speed = match mode {
            LocomotionMode::Ground => 5.5,
            LocomotionMode::Swim => 3.4,
            LocomotionMode::Flight6DoF => 12.0,
        };
        if jump_pressed {
            self.jump_buffer_sec = 0.14;
        } else {
            self.jump_buffer_sec = (self.jump_buffer_sec - dt).max(0.0);
        }

        let dir = Vec3::new(move_xz[0], 0.0, move_xz[1]);
        let ndir = if dir.magnitude_squared() > 1.0 {
            dir.normalize()
        } else {
            dir
        };
        self.velocity.x = ndir.x * speed;
        self.velocity.z = ndir.z * speed;

        if self.grounded {
            self.coyote_timer_sec = 0.12;
        } else {
            self.coyote_timer_sec = (self.coyote_timer_sec - dt).max(0.0);
        }

        if self.jump_buffer_sec > 0.0 && (self.grounded || self.coyote_timer_sec > 0.0) {
            if !self.grounded && self.coyote_timer_sec > 0.0 {
                self.coyote_triggers += 1;
            }
            if !jump_pressed {
                self.input_buffer_triggers += 1;
            }
            self.velocity.y = 6.2;
            self.grounded = false;
            self.coyote_timer_sec = 0.0;
            self.jump_buffer_sec = 0.0;
        }

        let grav = if mode == LocomotionMode::Swim {
            -2.0
        } else {
            -16.0
        };
        self.velocity.y += grav * dt;
        self.position += self.velocity * dt;

        if let Some(ground_y) = hf.sample_height(self.position.x, self.position.z)
            && self.position.y <= ground_y
        {
            self.position.y = ground_y;
            self.velocity.y = 0.0;
            self.grounded = true;
        } else {
            self.grounded = false;
        }
    }
}

/// Spring-arm third-person camera rig with `_camera_collision` BVH sweep and cave ceiling clamp.
#[derive(Clone, Copy, Debug)]
pub struct SpringArmCamera {
    pub arm_length: f32,
    pub min_length: f32,
    pub ceiling_y_clamp: Option<f32>,
}

impl Default for SpringArmCamera {
    fn default() -> Self {
        Self {
            arm_length: 6.5,
            min_length: 1.0,
            ceiling_y_clamp: None,
        }
    }
}

impl SpringArmCamera {
    pub fn resolve_position(
        &self,
        pivot: Vec3,
        desired_dir_from_pivot: Vec3,
        bvh: &CollisionBvh,
    ) -> Vec3 {
        let dir = safe_normalize(&desired_dir_from_pivot);
        let dist = match bvh.raycast(pivot, dir, self.arm_length, LAYER_CAMERA_COLLISION) {
            Some(hit) => (hit.distance - 0.25).max(self.min_length),
            None => self.arm_length,
        };
        let mut cam_pos = pivot + dir * dist;
        if let Some(ceil) = self.ceiling_y_clamp {
            cam_pos.y = cam_pos.y.min(ceil - 0.2);
        }
        cam_pos
    }
}
