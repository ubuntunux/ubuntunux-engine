//! Deterministic `rapier3d 0.36` physics world (`Phase 2-A` + `Phase 8-C`):
//! - Verified LH (Y-Up) <-> RH (Rapier3D Y-Up) coordinate conversion
//! - Compound colliders & interaction masks
//! - Static `HeightField` terrain collider
//! - Bone-capsule hitboxes + FPS rewind snapshot ring buffer
//! - Data-driven joint-limited ragdoll solver

pub mod ragdoll;
pub mod shapes;

pub use ragdoll::{RagdollJointSpec, RagdollNodeState, RagdollProfile};
pub use shapes::{ColliderShape, CompoundCollider};

use crate::anim::{AnimationPose, SkeletonAsset};
use crate::spatial::HeightField;
use core_ids::EntityId;
use core_math::{Mat4, Vec3};
use nalgebra::{Quaternion, Vector3};
use ragdoll::{clamp_whiplash, spawn_jointed_ragdoll_bodies};
use rapier3d::parry::utils::Array2;
use rapier3d::prelude::{
    BroadPhaseBvh, CCDSolver, ColliderBuilder, ColliderHandle, ColliderSet, DefaultBroadPhase,
    ImpulseJointSet, IntegrationParameters, IslandManager, MultibodyJointSet, NarrowPhase,
    PhysicsPipeline, Pose, QueryFilter, Ray, RigidBodyBuilder, RigidBodyHandle, RigidBodySet,
    Rotation, SoftBodySet, Vec3 as RVec3,
};
use shapes::build_rapier_collider;
use std::collections::{BTreeMap, VecDeque};

const ITEM_SOLVER_ITERS: usize = 4;
const RAGDOLL_SOLVER_ITERS: usize = 12;
const DYNAMIC_CCD_SPEED_MIN: f32 = 2.5;
const DYNAMIC_CCD_SPEED_MAX: f32 = 4.0;

#[inline]
pub fn lh_to_rh_polar(v: Vec3) -> RVec3 {
    RVec3::new(v.x, v.y, -v.z)
}

#[inline]
pub fn rh_to_lh_polar(v: RVec3) -> Vec3 {
    Vec3::new(v.x, v.y, -v.z)
}

#[inline]
pub fn lh_to_rh_quat(q: Quaternion<f32>) -> Rotation {
    let n = q.norm().max(1e-8);
    Rotation::from_xyzw(-q.i / n, -q.j / n, q.k / n, q.w / n).normalize()
}

/// Bone-attached capsule hitbox spec used for melee/FPS hit queries and ragdoll bodies.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneCapsuleHitbox {
    pub entity: EntityId,
    pub bone_name: String,
    pub start: Vec3,
    pub end: Vec3,
    pub radius: f32,
}

#[derive(Clone, Debug)]
struct HitboxFrameSnapshot {
    tick: u64,
    capsules: Vec<BoneCapsuleHitbox>,
}

/// Deterministic `rapier3d 0.36` simulation wrapper.
pub struct PhysicsWorld {
    gravity: RVec3,
    params: IntegrationParameters,
    pipeline: PhysicsPipeline,
    islands: IslandManager,
    broad_phase: DefaultBroadPhase,
    narrow_phase: NarrowPhase,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    impulse_joints: ImpulseJointSet,
    multibody_joints: MultibodyJointSet,
    soft_bodies: SoftBodySet,
    ccd_solver: CCDSolver,
    heightfield_collider: Option<ColliderHandle>,
    entity_bodies: BTreeMap<EntityId, RigidBodyHandle>,
    ragdolls: BTreeMap<EntityId, Vec<RagdollNodeState>>,
    pose_front: Vec<(EntityId, Vec<Vec3>)>,
    pose_back: Vec<(EntityId, Vec<Vec3>)>,
    rewind_ring: VecDeque<HitboxFrameSnapshot>,
    rewind_capacity: usize,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new(Vec3::new(0.0, -9.81, 0.0), 60)
    }
}

impl PhysicsWorld {
    pub fn new(gravity_lh: Vec3, rewind_capacity: usize) -> Self {
        Self {
            gravity: lh_to_rh_polar(gravity_lh),
            params: IntegrationParameters::default(),
            pipeline: PhysicsPipeline::new(),
            islands: IslandManager::new(),
            broad_phase: BroadPhaseBvh::new(),
            narrow_phase: NarrowPhase::new(),
            bodies: RigidBodySet::new(),
            colliders: ColliderSet::new(),
            impulse_joints: ImpulseJointSet::new(),
            multibody_joints: MultibodyJointSet::new(),
            soft_bodies: SoftBodySet::new(),
            ccd_solver: CCDSolver::new(),
            heightfield_collider: None,
            entity_bodies: BTreeMap::new(),
            ragdolls: BTreeMap::new(),
            pose_front: Vec::new(),
            pose_back: Vec::new(),
            rewind_ring: VecDeque::with_capacity(rewind_capacity.max(1)),
            rewind_capacity: rewind_capacity.max(1),
        }
    }

    /// Registers a static `HeightField` collider matching CPU spatial heightfield.
    pub fn set_heightfield(&mut self, hf: &HeightField) {
        if let Some(old) = self.heightfield_collider.take() {
            self.colliders.remove(
                old,
                &mut self.islands,
                &mut self.bodies,
                &mut self.soft_bodies,
                true,
            );
        }
        let nrows = hf.height as usize;
        let ncols = hf.width as usize;
        let mut heights = Array2::new(nrows, ncols, vec![0.0_f32; nrows * ncols]);
        for z in 0..nrows {
            for x in 0..ncols {
                let src_z = nrows - 1 - z;
                heights[(z, x)] = hf.heights[src_z * ncols + x];
            }
        }
        let size_x = (ncols - 1) as f32 * hf.cell_size_m;
        let size_z = (nrows - 1) as f32 * hf.cell_size_m;
        let center_x = hf.origin_xz[0] + size_x * 0.5;
        let center_z = hf.origin_xz[1] + size_z * 0.5;
        let collider = ColliderBuilder::heightfield(heights, RVec3::new(size_x, 1.0, size_z))
            .position(Pose::from_translation(lh_to_rh_polar(Vec3::new(
                center_x, 0.0, center_z,
            ))))
            .friction(0.85)
            .build();
        self.heightfield_collider = Some(self.colliders.insert(collider));
    }

    /// Adds a static or dynamic body with compound Box/Sphere/Capsule/ConvexHull shapes.
    pub fn add_compound_body(
        &mut self,
        entity: EntityId,
        pos_lh: Vec3,
        compound: &CompoundCollider,
        is_dynamic: bool,
    ) -> RigidBodyHandle {
        let builder = if is_dynamic {
            RigidBodyBuilder::dynamic()
                .linear_damping(0.25)
                .angular_damping(0.35)
        } else {
            RigidBodyBuilder::fixed()
        };
        let handle = self
            .bodies
            .insert(builder.translation(lh_to_rh_polar(pos_lh)).build());
        for (local, shape) in &compound.parts {
            let col = build_rapier_collider(shape, local, 0.85, 0.15).build();
            self.colliders
                .insert_with_parent(col, handle, &mut self.bodies);
        }
        self.entity_bodies.insert(entity, handle);
        handle
    }

    /// Adds a dynamic body with velocity-gated CCD heuristic and rolling resistance damping.
    pub fn add_dynamic_sphere(
        &mut self,
        entity: EntityId,
        pos_lh: Vec3,
        radius: f32,
        initial_vel_lh: Vec3,
    ) -> RigidBodyHandle {
        let speed = initial_vel_lh.magnitude();
        let ccd_threshold = (radius * 20.0).clamp(DYNAMIC_CCD_SPEED_MIN, DYNAMIC_CCD_SPEED_MAX);
        let enable_ccd = speed >= ccd_threshold;
        let body = RigidBodyBuilder::dynamic()
            .translation(lh_to_rh_polar(pos_lh))
            .linvel(lh_to_rh_polar(initial_vel_lh))
            .linear_damping(0.25)
            .angular_damping(0.35)
            .ccd_enabled(enable_ccd)
            .build();
        let handle = self.bodies.insert(body);
        let col = ColliderBuilder::ball(radius.max(0.05))
            .restitution(0.2)
            .friction(0.8)
            .build();
        self.colliders
            .insert_with_parent(col, handle, &mut self.bodies);
        self.entity_bodies.insert(entity, handle);
        handle
    }

    /// Spawns a compact 2-node ragdoll with whiplash clamping (backward-compatible helper).
    pub fn spawn_ragdoll(&mut self, entity: EntityId, hip_pos_lh: Vec3, impulse_lh: Vec3) {
        let clamped_dv = clamp_whiplash(impulse_lh);
        let mut nodes = Vec::with_capacity(2);
        for (idx, (name, offset_y)) in [("pelvis", 0.9_f32), ("chest", 1.45_f32)]
            .into_iter()
            .enumerate()
        {
            let body = RigidBodyBuilder::dynamic()
                .translation(lh_to_rh_polar(hip_pos_lh + Vec3::new(0.0, offset_y, 0.0)))
                .linvel(lh_to_rh_polar(clamped_dv * (1.0 + idx as f32 * 0.25)))
                .linear_damping(0.55)
                .angular_damping(1.0)
                .build();
            let handle = self.bodies.insert(body);
            let col = ColliderBuilder::capsule_y(0.2, 0.18)
                .restitution(0.12)
                .friction(0.95)
                .build();
            self.colliders
                .insert_with_parent(col, handle, &mut self.bodies);
            nodes.push(RagdollNodeState {
                body: handle,
                bone_name: name.to_owned(),
                last_pos: hip_pos_lh + Vec3::new(0.0, offset_y, 0.0),
                frozen: false,
            });
        }
        self.ragdolls.insert(entity, nodes);
    }

    /// Spawns a data-driven joint-limited ragdoll matched to a live skeleton pose.
    pub fn spawn_jointed_ragdoll(
        &mut self,
        entity: EntityId,
        skeleton: &SkeletonAsset,
        pose: &AnimationPose,
        owner_world: &Mat4,
        impulse_lh: Vec3,
        profile: &RagdollProfile,
    ) {
        let nodes = spawn_jointed_ragdoll_bodies(
            &mut self.bodies,
            &mut self.colliders,
            &mut self.impulse_joints,
            skeleton,
            pose,
            owner_world,
            impulse_lh,
            profile,
        );
        self.ragdolls.insert(entity, nodes);
    }

    pub fn ragdoll_positions(&self, entity: EntityId) -> Vec<Vec3> {
        self.ragdolls
            .get(&entity)
            .map(|ns| ns.iter().map(|n| n.last_pos).collect())
            .unwrap_or_default()
    }

    pub fn entity_position(&self, entity: EntityId) -> Option<Vec3> {
        let h = *self.entity_bodies.get(&entity)?;
        let b = self.bodies.get(h)?;
        Some(rh_to_lh_polar(b.translation()))
    }

    pub fn active_ragdoll_count(&self) -> usize {
        self.ragdolls
            .values()
            .filter(|nodes| nodes.iter().any(|n| !n.frozen))
            .count()
    }

    /// Steps Rapier3D deterministically with adaptive solver iterations (`4` item / `12` ragdoll).
    pub fn step(&mut self, dt_sec: f32) {
        self.params.dt = dt_sec;
        self.params.num_solver_iterations = if self.active_ragdoll_count() > 0 {
            RAGDOLL_SOLVER_ITERS
        } else {
            ITEM_SOLVER_ITERS
        };
        self.pipeline.step(
            self.gravity,
            &self.params,
            &mut self.islands,
            &mut self.broad_phase,
            &mut self.narrow_phase,
            &mut self.bodies,
            &mut self.colliders,
            &mut self.impulse_joints,
            &mut self.multibody_joints,
            &mut self.soft_bodies,
            &mut self.ccd_solver,
            &(),
            &(),
        );
        self.pose_back.clear();
        for (&eid, nodes) in &mut self.ragdolls {
            let mut positions = Vec::with_capacity(nodes.len());
            for node in nodes.iter_mut() {
                if node.frozen {
                    positions.push(node.last_pos);
                    continue;
                }
                if let Some(body) = self.bodies.get(node.body) {
                    let pos = rh_to_lh_polar(body.translation());
                    if body.linvel().length() < 0.05 && body.is_sleeping() {
                        node.frozen = true;
                    }
                    node.last_pos = pos;
                    positions.push(pos);
                }
            }
            self.pose_back.push((eid, positions));
        }
        std::mem::swap(&mut self.pose_front, &mut self.pose_back);
    }

    pub fn raycast(&self, origin_lh: Vec3, dir_lh: Vec3, max_dist: f32) -> Option<(f32, Vec3)> {
        if dir_lh.magnitude_squared() <= 1e-8 {
            return None;
        }
        let ndir = dir_lh.normalize();
        let query = self.broad_phase.as_query_pipeline(
            self.narrow_phase.query_dispatcher(),
            &self.bodies,
            &self.colliders,
            QueryFilter::default(),
        );
        let ray = Ray::new(lh_to_rh_polar(origin_lh), lh_to_rh_polar(ndir));
        let (_col, toi) = query.cast_ray(&ray, max_dist, true)?;
        Some((toi, origin_lh + ndir * toi))
    }

    pub fn record_hitbox_snapshot(&mut self, tick: u64, capsules: Vec<BoneCapsuleHitbox>) {
        if self.rewind_ring.len() >= self.rewind_capacity {
            self.rewind_ring.pop_front();
        }
        self.rewind_ring
            .push_back(HitboxFrameSnapshot { tick, capsules });
    }

    pub fn raycast_hitbox_at_tick(
        &self,
        target_tick: u64,
        origin: Vec3,
        dir: Vec3,
        max_dist: f32,
    ) -> Option<(EntityId, String, f32)> {
        let snap = self.rewind_ring.iter().find(|s| s.tick == target_tick)?;
        let ndir = if dir.magnitude_squared() > 1e-8 {
            dir.normalize()
        } else {
            Vec3::new(0.0, 0.0, 1.0)
        };
        let ray_end = origin + ndir * max_dist.max(0.0);
        let mut best: Option<(EntityId, String, f32)> = None;
        for cap in &snap.capsules {
            let (dist_sq, s_frac, _t_frac) =
                closest_points_segments_dist_sq(origin, ray_end, cap.start, cap.end);
            let hit_dist = s_frac * max_dist.max(0.0);
            if dist_sq <= cap.radius * cap.radius
                && best.as_ref().map(|b| hit_dist < b.2).unwrap_or(true)
            {
                best = Some((cap.entity, cap.bone_name.clone(), hit_dist));
            }
        }
        best
    }
}

/// Computes exact squared distance and `(s, t) ∈ [0, 1]` between segments `p1..q1` and `p2..q2`.
pub(crate) fn closest_points_segments_dist_sq(
    p1: Vec3,
    q1: Vec3,
    p2: Vec3,
    q2: Vec3,
) -> (f32, f32, f32) {
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.dot(&d1);
    let e = d2.dot(&d2);
    let f = d2.dot(&r);
    let (s, t) = if a <= 1e-8 && e <= 1e-8 {
        (0.0, 0.0)
    } else if a <= 1e-8 {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(&r);
        if e <= 1e-8 {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(&d2);
            let denom = a * e - b * b;
            let mut s = if denom.abs() > 1e-8 {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };
    let c1 = p1 + d1 * s;
    let c2 = p2 + d2 * t;
    ((c1 - c2).magnitude_squared(), s, t)
}

pub fn verify_quat_roundtrip_norm(q: Vector3<f32>) -> f32 {
    let qq = Quaternion::new(1.0, q.x, q.y, q.z).normalize();
    lh_to_rh_quat(qq).length()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raycast_normalizes_direction_and_hitbox_rewind_hits_capsule_tip() {
        let mut pw = PhysicsWorld::default();
        let hf = HeightField::flat(11, 11, 2.0, 0.0);
        pw.set_heightfield(&hf);
        pw.step(1.0 / 60.0);
        let (toi, hit_pt) = pw
            .raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, -5.0, 0.0), 20.0)
            .expect("hits ground");
        assert!((toi - 5.0).abs() < 0.05);
        assert!(hit_pt.y.abs() < 0.05);

        let target = EntityId::new(1, 1);
        pw.record_hitbox_snapshot(
            7,
            vec![BoneCapsuleHitbox {
                entity: target,
                bone_name: "spine_tall".to_owned(),
                start: Vec3::new(0.0, 0.0, 3.0),
                end: Vec3::new(0.0, 2.0, 3.0),
                radius: 0.2,
            }],
        );
        let hit = pw
            .raycast_hitbox_at_tick(7, Vec3::new(0.0, 1.95, 0.0), Vec3::new(0.0, 0.0, 1.0), 10.0)
            .expect("hits tall capsule tip");
        assert_eq!(hit.0, target);
        assert!((hit.2 - 3.0).abs() < 0.25);
    }
}
