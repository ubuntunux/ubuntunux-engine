//! Data-driven joint-limited ragdoll builder for `rapier3d 0.36` (`Phase 8-C`).

use crate::anim::{AnimationPose, SkeletonAsset};
use crate::physics::lh_to_rh_polar;
use core_math::{Mat4, Vec3};
use nalgebra::Vector4;
use rapier3d::prelude::{
    ColliderBuilder, ColliderSet, GenericJointBuilder, ImpulseJointSet, JointAxesMask, JointAxis,
    RigidBodyBuilder, RigidBodyHandle, RigidBodySet,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const RAGDOLL_MAX_WHIPLASH_DV: f32 = 3.5;

/// Double-buffered ragdoll pose entry avoiding per-frame heap allocations.
#[derive(Clone, Debug)]
pub struct RagdollNodeState {
    pub body: RigidBodyHandle,
    pub bone_name: String,
    pub last_pos: Vec3,
    pub frozen: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RagdollJointSpec {
    pub bone_name: String,
    pub parent_bone: Option<String>,
    pub half_length: f32,
    pub radius: f32,
    pub swing_limit_rad: f32,
    pub twist_limit_rad: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RagdollProfile {
    pub joints: Vec<RagdollJointSpec>,
}

impl RagdollProfile {
    pub fn default_humanoid() -> Self {
        Self {
            joints: vec![
                RagdollJointSpec {
                    bone_name: "pelvis".to_owned(),
                    parent_bone: None,
                    half_length: 0.14,
                    radius: 0.16,
                    swing_limit_rad: 0.0,
                    twist_limit_rad: 0.0,
                },
                RagdollJointSpec {
                    bone_name: "chest".to_owned(),
                    parent_bone: Some("pelvis".to_owned()),
                    half_length: 0.18,
                    radius: 0.18,
                    swing_limit_rad: 0.55,
                    twist_limit_rad: 0.35,
                },
                RagdollJointSpec {
                    bone_name: "head".to_owned(),
                    parent_bone: Some("chest".to_owned()),
                    half_length: 0.08,
                    radius: 0.12,
                    swing_limit_rad: 0.65,
                    twist_limit_rad: 0.55,
                },
                RagdollJointSpec {
                    bone_name: "upper_arm_r".to_owned(),
                    parent_bone: Some("chest".to_owned()),
                    half_length: 0.16,
                    radius: 0.08,
                    swing_limit_rad: 1.15,
                    twist_limit_rad: 0.65,
                },
                RagdollJointSpec {
                    bone_name: "thigh_l".to_owned(),
                    parent_bone: Some("pelvis".to_owned()),
                    half_length: 0.20,
                    radius: 0.10,
                    swing_limit_rad: 0.95,
                    twist_limit_rad: 0.40,
                },
            ],
        }
    }
}

pub(crate) fn clamp_whiplash(impulse_lh: Vec3) -> Vec3 {
    if impulse_lh.magnitude() > RAGDOLL_MAX_WHIPLASH_DV {
        impulse_lh.normalize() * RAGDOLL_MAX_WHIPLASH_DV
    } else {
        impulse_lh
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_jointed_ragdoll_bodies(
    bodies: &mut RigidBodySet,
    colliders: &mut ColliderSet,
    impulse_joints: &mut ImpulseJointSet,
    skeleton: &SkeletonAsset,
    pose: &AnimationPose,
    owner_world: &Mat4,
    impulse_lh: Vec3,
    profile: &RagdollProfile,
) -> Vec<RagdollNodeState> {
    let clamped_dv = clamp_whiplash(impulse_lh);
    let (models, _) = skeleton.evaluate_skin_matrices(pose);
    let mut nodes = Vec::with_capacity(profile.joints.len());
    let mut handle_by_bone: BTreeMap<String, (RigidBodyHandle, Vec3)> = BTreeMap::new();

    for (idx, spec) in profile.joints.iter().enumerate() {
        let local_m = skeleton
            .find_bone(&spec.bone_name)
            .and_then(|bi| models.get(bi))
            .copied()
            .unwrap_or_else(|| {
                Mat4::new_translation(&Vec3::new(0.0, 0.9 + idx as f32 * 0.28, 0.0))
            });
        let wp = (*owner_world * local_m * Vector4::new(0.0, 0.0, 0.0, 1.0)).xyz();
        let body = RigidBodyBuilder::dynamic()
            .translation(lh_to_rh_polar(wp))
            .linvel(lh_to_rh_polar(clamped_dv * (1.0 + idx as f32 * 0.1)))
            .linear_damping(0.55)
            .angular_damping(1.2)
            .build();
        let handle = bodies.insert(body);
        let col = ColliderBuilder::capsule_y(spec.half_length.max(0.05), spec.radius.max(0.05))
            .restitution(0.1)
            .friction(0.95)
            .build();
        colliders.insert_with_parent(col, handle, bodies);
        handle_by_bone.insert(spec.bone_name.clone(), (handle, wp));

        if let Some(ref parent_name) = spec.parent_bone
            && let Some(&(parent_h, parent_wp)) = handle_by_bone.get(parent_name)
        {
            let anchor_parent = lh_to_rh_polar((wp - parent_wp) * 0.5);
            let anchor_child = lh_to_rh_polar((parent_wp - wp) * 0.5);
            let joint = GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES)
                .local_anchor1(anchor_parent)
                .local_anchor2(anchor_child)
                .limits(
                    JointAxis::AngX,
                    [-spec.swing_limit_rad, spec.swing_limit_rad],
                )
                .limits(
                    JointAxis::AngY,
                    [-spec.twist_limit_rad, spec.twist_limit_rad],
                )
                .limits(
                    JointAxis::AngZ,
                    [-spec.swing_limit_rad, spec.swing_limit_rad],
                )
                .build();
            impulse_joints.insert(parent_h, handle, joint, true);
        }

        nodes.push(RagdollNodeState {
            body: handle,
            bone_name: spec.bone_name.clone(),
            last_pos: wp,
            frozen: false,
        });
    }
    nodes
}
