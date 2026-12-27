//! 65-bone skeletal animation, Master-Pose sync, dynamic weapon sockets,
//! rest-delta retargeting, rear-hemisphere aim attenuation & split face atlas (`Phase 3`).

use core_math::{Mat4, Transform, UnitQuat, Vec3, safe_normalize};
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
            out.local_transforms[dst_idx].rotation = dst_bone.rest_local.rotation * q_delta;
            // Preserve target bone length proportions (scale translation delta on root only).
            if dst_bone.parent_index.is_none() {
                out.local_transforms[dst_idx].position =
                    dst_bone.rest_local.position + (src_cur.position - src_rest.position);
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimationPose {
    pub local_transforms: Vec<Transform>,
}

/// Blends lower-body and upper-body animation poses using each bone's `is_upper_body` mask.
pub fn blend_upper_lower_body(
    skeleton: &SkeletonAsset,
    lower: &AnimationPose,
    upper: &AnimationPose,
    upper_weight: f32,
) -> AnimationPose {
    let w = upper_weight.clamp(0.0, 1.0);
    let mut out = lower.local_transforms.clone();
    for (i, bone) in skeleton.bones.iter().enumerate() {
        if bone.is_upper_body
            && let (Some(l), Some(u)) = (out.get_mut(i), upper.local_transforms.get(i))
        {
            *l = l.lerp(u, w);
        }
    }
    out.truncate(skeleton.bones.len());
    AnimationPose {
        local_transforms: out,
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

/// Bone socket definition (e.g. `hand_r_weapon` for GoldenHammer boss reward weapon swaps).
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

/// Attenuates head/torso aim tracking smoothly when target enters the rear hemisphere (`> 90°`).
#[inline]
pub fn attenuate_aim_rear_hemisphere(character_forward: Vec3, to_target: Vec3, weight: f32) -> f32 {
    let f = safe_normalize(&character_forward);
    let t = safe_normalize(&to_target);
    let dot = f.dot(&t);
    let factor = ((dot + 0.15) / 0.85).clamp(0.0, 1.0);
    weight.clamp(0.0, 1.0) * factor * factor
}

/// Split-face atlas UV lookup separating eyes (upper half) and mouth (lower half).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceAtlasUv {
    pub eye_uv_rect: [f32; 4],
    pub mouth_uv_rect: [f32; 4],
}

impl FaceAtlasUv {
    pub fn from_indices(eye_idx: u8, mouth_idx: u8, cols: u32, rows: u32) -> Self {
        let c = cols.max(1);
        let r = rows.max(1);
        let rect = |idx: u8, y_offset: f32| {
            let cx = (u32::from(idx) % c) as f32;
            let ry = ((u32::from(idx) / c) % r) as f32;
            let du = 1.0 / c as f32;
            let dv = 0.5 / r as f32;
            [cx * du, y_offset + ry * dv, du, dv]
        };
        Self {
            eye_uv_rect: rect(eye_idx, 0.0),
            mouth_uv_rect: rect(mouth_idx, 0.5),
        }
    }
}

/// Helper to create a clean unit quaternion from Y-axis yaw for tests/sockets.
pub fn yaw_quat(yaw_rad: f32) -> UnitQuat {
    UnitQuat::from_axis_angle(&Vec3::y_axis(), yaw_rad)
}
