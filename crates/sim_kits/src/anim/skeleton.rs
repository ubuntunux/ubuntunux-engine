//! Layer 1 skeleton, pose, Master-Pose sync, retargeting & dynamic socket math (`Phase 8-B`).

use core_math::{Mat4, Quat, Transform, UnitQuat, Vec3};
use core_schema::SkeletonData;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_SKIN_BONES: usize = 65;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoneDef {
    pub name: String,
    pub parent_index: Option<usize>,
    pub rest_local: Transform,
    pub inverse_bind: [[f32; 4]; 4],
    pub is_upper_body: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkeletonAsset {
    pub name: String,
    pub bones: Vec<BoneDef>,
    pub bone_index_by_name: BTreeMap<String, usize>,
}

impl SkeletonAsset {
    pub fn from_bones(name: &str, bones: Vec<BoneDef>) -> Self {
        let capped: Vec<BoneDef> = bones.into_iter().take(MAX_SKIN_BONES).collect();
        let bone_index_by_name = capped
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.clone(), i))
            .collect();
        Self {
            name: name.to_owned(),
            bones: capped,
            bone_index_by_name,
        }
    }

    pub fn from_schema(data: &SkeletonData) -> Self {
        let bones = data
            .bones
            .iter()
            .map(|b| BoneDef {
                name: b.name.clone(),
                parent_index: b.parent_index,
                rest_local: b.rest_local,
                inverse_bind: b.inverse_bind,
                is_upper_body: b.is_upper_body,
            })
            .collect();
        Self::from_bones(&data.name, bones)
    }

    pub fn find_bone(&self, name: &str) -> Option<usize> {
        self.bone_index_by_name.get(name).copied()
    }

    pub fn rest_pose(&self) -> AnimationPose {
        AnimationPose {
            local_transforms: self.bones.iter().map(|b| b.rest_local).collect(),
        }
    }

    /// Computes final model-space bone transforms and skinning matrices (`model * inv_bind`).
    pub fn evaluate_skin_matrices(&self, pose: &AnimationPose) -> (Vec<Mat4>, Vec<[[f32; 4]; 4]>) {
        let count = self.bones.len();
        let mut model_mats = vec![Mat4::identity(); count];
        let mut skin_mats = vec![Mat4::identity().data.0; count];

        for i in 0..count {
            let local = pose
                .local_transforms
                .get(i)
                .copied()
                .unwrap_or(self.bones[i].rest_local)
                .to_matrix();
            let model = if let Some(p) = self.bones[i].parent_index {
                model_mats.get(p).copied().unwrap_or_else(Mat4::identity) * local
            } else {
                local
            };
            model_mats[i] = model;
            let inv_bind = Mat4::from(self.bones[i].inverse_bind);
            skin_mats[i] = (model * inv_bind).data.0;
        }
        (model_mats, skin_mats)
    }

    /// Rest-delta proportion-preserving retargeting from `source_skel` onto `self`.
    pub fn retarget_pose_rest_delta(
        &self,
        source_skel: &SkeletonAsset,
        source_pose: &AnimationPose,
    ) -> AnimationPose {
        let mut out = self.rest_pose();
        for (dst_idx, dst_bone) in self.bones.iter().enumerate() {
            let Some(src_idx) = source_skel.find_bone(&dst_bone.name) else {
                continue;
            };
            let src_rest = source_skel.bones[src_idx].rest_local;
            let src_cur = source_pose
                .local_transforms
                .get(src_idx)
                .copied()
                .unwrap_or(src_rest);
            let q_delta = src_rest.rotation.conjugate() * src_cur.rotation;
            out.local_transforms[dst_idx].rotation =
                UnitQuat::new_normalize(dst_bone.rest_local.rotation * q_delta).into_inner();
            // Preserve target bone length proportions (scale translation delta on root only).
            if dst_bone.parent_index.is_none() {
                let src_h = source_skel.bones[src_idx]
                    .rest_local
                    .position
                    .y
                    .abs()
                    .max(0.25);
                let dst_h = dst_bone.rest_local.position.y.abs().max(0.25);
                let ratio = dst_h / src_h;
                out.local_transforms[dst_idx].position =
                    dst_bone.rest_local.position + (src_cur.position - src_rest.position) * ratio;
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimationPose {
    pub local_transforms: Vec<Transform>,
}

impl AnimationPose {
    /// Deterministic bone-wise lerp between `self` and `other`.
    pub fn lerp(&self, other: &Self, alpha: f32) -> Self {
        let t = alpha.clamp(0.0, 1.0);
        let n = self
            .local_transforms
            .len()
            .min(other.local_transforms.len());
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(self.local_transforms[i].lerp(&other.local_transforms[i], t));
        }
        Self {
            local_transforms: out,
        }
    }

    /// Canonical little-endian BLAKE3 digest of every bone transform (for twin-run checks).
    pub fn hash_blake3(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        for tf in &self.local_transforms {
            for v in [
                tf.position.x,
                tf.position.y,
                tf.position.z,
                tf.rotation.i,
                tf.rotation.j,
                tf.rotation.k,
                tf.rotation.w,
                tf.scale.x,
                tf.scale.y,
                tf.scale.z,
            ] {
                let norm = if v == 0.0 { 0.0_f32 } else { v };
                hasher.update(&norm.to_le_bytes());
            }
        }
        hasher.finalize().to_hex().to_string()
    }
}

/// Master-Pose skeleton synchronizer allowing modular armor/equipment to share one bone evaluation.
#[derive(Clone, Debug, Default)]
pub struct MasterPoseSync {
    pub master_skin_matrices: Vec<[[f32; 4]; 4]>,
    pub master_model_matrices: Vec<Mat4>,
}

impl MasterPoseSync {
    pub fn update_from_master(&mut self, skeleton: &SkeletonAsset, pose: &AnimationPose) {
        let (models, skins) = skeleton.evaluate_skin_matrices(pose);
        self.master_model_matrices = models;
        self.master_skin_matrices = skins;
    }

    pub fn copy_for_follower(&self) -> &[[[f32; 4]; 4]] {
        &self.master_skin_matrices
    }
}

/// Bone socket definition (e.g. `hand_r_weapon` for weapon/accessory swaps).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoneSocketDef {
    pub socket_name: String,
    pub bone_name: String,
    pub local_offset: Transform,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SocketAttachment {
    pub socket_name: String,
    pub asset_id: String,
}

/// Evaluates world-space transform matrix for an attached weapon/accessory socket.
pub fn evaluate_socket_world_matrix(
    owner_world: &Mat4,
    skeleton: &SkeletonAsset,
    master_model_mats: &[Mat4],
    socket: &BoneSocketDef,
) -> Option<Mat4> {
    let bone_idx = skeleton.find_bone(&socket.bone_name)?;
    let bone_model = master_model_mats.get(bone_idx)?;
    Some(*owner_world * *bone_model * socket.local_offset.to_matrix())
}

/// Shortest-arc deterministic quaternion slerp between two unit quaternions.
pub fn slerp_shortest_arc(a: Quat, b: Quat, t: f32) -> Quat {
    let qa = UnitQuat::new_normalize(a);
    let qb_raw = if a.coords.dot(&b.coords) < 0.0 { -b } else { b };
    let qb = UnitQuat::new_normalize(qb_raw);
    qa.slerp(&qb, t.clamp(0.0, 1.0)).into_inner()
}

/// Helper to create a clean unit quaternion from Y-axis yaw for tests/sockets.
pub fn yaw_quat(yaw_rad: f32) -> UnitQuat {
    UnitQuat::from_axis_angle(&Vec3::y_axis(), yaw_rad)
}
