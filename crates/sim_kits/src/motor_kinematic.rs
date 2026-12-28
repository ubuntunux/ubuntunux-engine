//! Deterministic `KinematicCharacterMotor`: slope limit, stair step-up, wall slide,
//! actor capsule separation, coyote/buffered jump & damped external impulses (`Phase 8-C`).

use crate::motor::LocomotionMode;
use crate::spatial::HeightField;
use crate::spatial_bvh::{CollisionBvh, LAYER_DEFAULT};
use core_ids::EntityId;
use core_math::{Aabb, Vec3};
use sim_world::BehaviorRegistry;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KinematicMotorConfig {
    pub capsule_radius: f32,
    pub capsule_height: f32,
    pub max_slope_deg: f32,
    pub step_height_m: f32,
    pub max_speed_mps: f32,
    pub gravity_mps2: f32,
    pub jump_speed_mps: f32,
    pub coyote_time_sec: f32,
    pub jump_buffer_sec: f32,
    pub impulse_damping: f32,
    pub substep_max_move_m: f32,
}

impl Default for KinematicMotorConfig {
    fn default() -> Self {
        Self {
            capsule_radius: 0.35,
            capsule_height: 1.75,
            max_slope_deg: 46.0,
            step_height_m: 0.38,
            max_speed_mps: 6.0,
            gravity_mps2: -18.0,
            jump_speed_mps: 6.5,
            coyote_time_sec: 0.12,
            jump_buffer_sec: 0.14,
            impulse_damping: 7.5,
            substep_max_move_m: 0.15,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KinematicMotorInput {
    pub move_xz: [f32; 2],
    pub jump_pressed: bool,
    pub root_motion_delta: Vec3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KinematicMotorStepReport {
    pub grounded: bool,
    pub stepped_up: bool,
    pub wall_slid: bool,
    pub slope_rejected: bool,
    pub floor_safety_clamped: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct KinematicCharacterMotor {
    pub position: Vec3,
    pub velocity: Vec3,
    pub external_impulse: Vec3,
    pub grounded: bool,
    pub coyote_timer_sec: f32,
    pub jump_buffer_sec: f32,
    pub coyote_triggers: u32,
    pub input_buffer_triggers: u32,
    pub config: KinematicMotorConfig,
}

impl Default for KinematicCharacterMotor {
    fn default() -> Self {
        Self::new(Vec3::zeros(), KinematicMotorConfig::default())
    }
}

impl KinematicCharacterMotor {
    pub fn new(position: Vec3, config: KinematicMotorConfig) -> Self {
        Self {
            position,
            velocity: Vec3::zeros(),
            external_impulse: Vec3::zeros(),
            grounded: false,
            coyote_timer_sec: 0.0,
            jump_buffer_sec: 0.0,
            coyote_triggers: 0,
            input_buffer_triggers: 0,
            config,
        }
    }

    pub fn apply_impulse(&mut self, impulse: Vec3) {
        self.external_impulse += impulse;
    }

    fn actor_aabb_at(&self, pos: Vec3) -> Aabb {
        let r = self.config.capsule_radius;
        Aabb::new(
            Vec3::new(pos.x - r, pos.y + 0.02, pos.z - r),
            Vec3::new(pos.x + r, pos.y + self.config.capsule_height, pos.z + r),
        )
    }

    fn support_height(&self, pos: Vec3, hf: &HeightField, bvh: &CollisionBvh) -> (f32, bool) {
        let mut clamped = false;
        let mut best_y = match hf.sample_height(pos.x, pos.z) {
            Some(y) => y,
            None => {
                clamped = true;
                0.0
            }
        };
        let r = self.config.capsule_radius * 0.92;
        let foot_query = Aabb::new(
            Vec3::new(pos.x - r, pos.y - 0.35, pos.z - r),
            Vec3::new(
                pos.x + r,
                pos.y + self.config.step_height_m + 0.05,
                pos.z + r,
            ),
        );
        for vol in bvh.aabb_overlap(&foot_query, LAYER_DEFAULT) {
            if vol.aabb.max.y <= pos.y + self.config.step_height_m + 0.05 && vol.aabb.max.y > best_y
            {
                best_y = vol.aabb.max.y;
                clamped = false;
            }
        }
        (best_y, clamped)
    }

    pub fn step(
        &mut self,
        actor_key: &str,
        registry: &BehaviorRegistry,
        input: KinematicMotorInput,
        hf: &HeightField,
        bvh: &CollisionBvh,
        dt: f32,
    ) -> KinematicMotorStepReport {
        let mut rep = KinematicMotorStepReport::default();
        let mode = match registry.strategy("locomotion", actor_key) {
            Some("swim") => LocomotionMode::Swim,
            Some("flight") => LocomotionMode::Flight6DoF,
            _ => LocomotionMode::Ground,
        };
        let speed = match mode {
            LocomotionMode::Ground => self.config.max_speed_mps,
            LocomotionMode::Swim => self.config.max_speed_mps * 0.6,
            LocomotionMode::Flight6DoF => self.config.max_speed_mps * 2.0,
        };

        if input.jump_pressed {
            self.jump_buffer_sec = self.config.jump_buffer_sec;
        } else {
            self.jump_buffer_sec = (self.jump_buffer_sec - dt).max(0.0);
        }
        if self.grounded {
            self.coyote_timer_sec = self.config.coyote_time_sec;
        } else {
            self.coyote_timer_sec = (self.coyote_timer_sec - dt).max(0.0);
        }

        let dir = Vec3::new(input.move_xz[0], 0.0, input.move_xz[1]);
        let ndir = if dir.magnitude_squared() > 1.0 {
            dir.normalize()
        } else {
            dir
        };
        self.velocity.x = ndir.x * speed + self.external_impulse.x;
        self.velocity.z = ndir.z * speed + self.external_impulse.z;

        let damp = (-self.config.impulse_damping * dt).exp();
        self.external_impulse *= damp;
        if self.external_impulse.magnitude_squared() < 1e-5 {
            self.external_impulse = Vec3::zeros();
        }

        if self.jump_buffer_sec > 0.0 && (self.grounded || self.coyote_timer_sec > 0.0) {
            if !self.grounded && self.coyote_timer_sec > 0.0 {
                self.coyote_triggers += 1;
            }
            if !input.jump_pressed {
                self.input_buffer_triggers += 1;
            }
            self.velocity.y = self.config.jump_speed_mps;
            self.grounded = false;
            self.coyote_timer_sec = 0.0;
            self.jump_buffer_sec = 0.0;
        }

        // Sub-step horizontal motion to prevent wall/stair tunneling.
        let horiz_delta = Vec3::new(
            self.velocity.x * dt + input.root_motion_delta.x,
            0.0,
            self.velocity.z * dt + input.root_motion_delta.z,
        );
        let dist = horiz_delta.magnitude();
        let steps = ((dist / self.config.substep_max_move_m.max(0.02)).ceil() as usize).max(1);
        let step_d = horiz_delta / steps as f32;
        let cos_max_slope = core_math::degree_to_radian(self.config.max_slope_deg).cos();

        for _ in 0..steps {
            let candidate = self.position + step_d;
            let hf_normal = hf.sample_normal(candidate.x, candidate.z);
            let cur_y = hf
                .sample_height(self.position.x, self.position.z)
                .unwrap_or(self.position.y);
            let cand_y = hf.sample_height(candidate.x, candidate.z).unwrap_or(cur_y);
            if hf_normal.y < cos_max_slope && cand_y > cur_y + 1e-4 {
                rep.slope_rejected = true;
                continue;
            }

            let box_cand = self.actor_aabb_at(candidate);
            let hits = bvh.aabb_overlap(&box_cand, LAYER_DEFAULT);
            if hits.is_empty() {
                self.position.x = candidate.x;
                self.position.z = candidate.z;
                continue;
            }

            // Try stepping up if all overlapping obstacles are within step_height_m.
            let max_top = hits
                .iter()
                .map(|h| h.aabb.max.y)
                .fold(f32::NEG_INFINITY, f32::max);
            if max_top <= self.position.y + self.config.step_height_m {
                let raised = Vec3::new(candidate.x, max_top, candidate.z);
                let head_hits = bvh.aabb_overlap(&self.actor_aabb_at(raised), LAYER_DEFAULT);
                if head_hits.is_empty() {
                    self.position = raised;
                    rep.stepped_up = true;
                    continue;
                }
            }

            // Wall slide: try X-only then Z-only axis separation.
            rep.wall_slid = true;
            let try_x = Vec3::new(self.position.x + step_d.x, self.position.y, self.position.z);
            let try_z = Vec3::new(self.position.x, self.position.y, self.position.z + step_d.z);
            if step_d.x.abs() > 1e-5
                && bvh
                    .aabb_overlap(&self.actor_aabb_at(try_x), LAYER_DEFAULT)
                    .is_empty()
            {
                self.position.x = try_x.x;
            } else if step_d.z.abs() > 1e-5
                && bvh
                    .aabb_overlap(&self.actor_aabb_at(try_z), LAYER_DEFAULT)
                    .is_empty()
            {
                self.position.z = try_z.z;
            }
        }

        // Vertical gravity + walkable floor/stair resolution.
        self.velocity.y += self.config.gravity_mps2 * dt;
        self.position.y += self.velocity.y * dt;
        let (ground_y, clamped) = self.support_height(self.position, hf, bvh);
        rep.floor_safety_clamped = clamped;
        if self.position.y <= ground_y + 0.04 && self.velocity.y <= 0.0 {
            self.position.y = ground_y;
            self.velocity.y = 0.0;
            self.grounded = true;
        } else {
            self.grounded = false;
        }
        rep.grounded = self.grounded;
        rep
    }
}

/// Symmetrically separates overlapping actor capsules along XZ deterministically.
pub fn separate_actor_capsules(actors: &mut [(EntityId, Vec3, f32)]) -> usize {
    let mut separations = 0usize;
    let n = actors.len();
    for i in 0..n {
        for j in (i + 1)..n {
            let (dx, dz) = (actors[j].1.x - actors[i].1.x, actors[j].1.z - actors[i].1.z);
            let min_dist = actors[i].2 + actors[j].2;
            let d_sq = dx * dx + dz * dz;
            if d_sq < min_dist * min_dist {
                let d = d_sq.sqrt().max(1e-4);
                let push = (min_dist - d) * 0.5;
                let (nx, nz) = (dx / d, dz / d);
                actors[i].1.x -= nx * push;
                actors[i].1.z -= nz * push;
                actors[j].1.x += nx * push;
                actors[j].1.z += nz * push;
                separations += 1;
            }
        }
    }
    separations
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motor_climbs_stairs_slides_wall_and_separates_actors() {
        let hf = HeightField::flat(32, 32, 1.0, 0.0);
        let mut bvh = CollisionBvh::new();
        bvh.insert(
            EntityId::new(1, 1),
            Aabb::new(Vec3::new(-2.0, 0.0, 1.0), Vec3::new(2.0, 0.30, 2.0)),
            LAYER_DEFAULT,
        );
        bvh.insert(
            EntityId::new(2, 1),
            Aabb::new(Vec3::new(-12.0, 0.0, 3.0), Vec3::new(12.0, 3.0, 3.5)),
            LAYER_DEFAULT,
        );
        bvh.rebuild_sah();

        let reg = BehaviorRegistry::default();
        let mut m =
            KinematicCharacterMotor::new(Vec3::new(0.0, 0.0, 0.0), KinematicMotorConfig::default());
        m.grounded = true;
        let mut stepped = false;
        let mut slid = false;
        for _ in 0..90 {
            let rep = m.step(
                "hero",
                &reg,
                KinematicMotorInput {
                    move_xz: [0.3, 1.0],
                    ..Default::default()
                },
                &hf,
                &bvh,
                1.0 / 60.0,
            );
            stepped |= rep.stepped_up;
            slid |= rep.wall_slid;
        }
        assert!(stepped, "motor must step up 0.30 m stair");
        assert!(slid, "motor must slide along solid wall");
        assert!(m.position.z < 3.0, "motor must not tunnel through wall");

        let mut actors = [
            (EntityId::new(1, 1), Vec3::new(0.0, 0.0, 0.0), 0.5),
            (EntityId::new(2, 1), Vec3::new(0.4, 0.0, 0.0), 0.5),
        ];
        assert_eq!(separate_actor_capsules(&mut actors), 1);
        assert!((actors[1].1.x - actors[0].1.x).abs() >= 0.99);
    }
}
