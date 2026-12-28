//! Analytical 2-Bone IK, foot grounding, and rear-hemisphere attenuated aim IK (`Phase 8-B`).

use crate::anim::skeleton::{AnimationPose, SkeletonAsset, slerp_shortest_arc};
use core_math::{Mat4, Quat, UnitQuat, Vec3, Vec4, safe_normalize};

#[derive(Clone, Copy, Debug)]
pub struct TwoBoneIkInput {
    pub root_idx: usize,
    pub mid_idx: usize,
    pub end_idx: usize,
    pub target_model_pos: Vec3,
    pub pole_dir_model: Vec3,
    pub weight: f32,
}

fn mat_pos(m: &Mat4) -> Vec3 {
    Vec3::new(m[(0, 3)], m[(1, 3)], m[(2, 3)])
}

fn mat_rot(m: &Mat4) -> Quat {
    let c0 = safe_normalize(&Vec3::new(m[(0, 0)], m[(1, 0)], m[(2, 0)]));
    let c1 = safe_normalize(&Vec3::new(m[(0, 1)], m[(1, 1)], m[(2, 1)]));
    let c2 = safe_normalize(&Vec3::new(m[(0, 2)], m[(1, 2)], m[(2, 2)]));
    let r = nalgebra::Matrix3::from_columns(&[c0, c1, c2]);
    let rot = nalgebra::Rotation3::from_matrix_unchecked(r);
    UnitQuat::from_rotation_matrix(&rot).into_inner()
}

fn shortest_arc_quat(from_dir: Vec3, to_dir: Vec3) -> Quat {
    let f = safe_normalize(&from_dir);
    let t = safe_normalize(&to_dir);
    let dot = f.dot(&t).clamp(-1.0, 1.0);
    if dot > 0.999_99 {
        return Quat::identity();
    }
    if dot < -0.999_99 {
        let orth = if f.x.abs() < 0.9 {
            Vec3::x()
        } else {
            Vec3::y()
        };
        let axis = safe_normalize(&f.cross(&orth));
        return UnitQuat::from_axis_angle(
            &nalgebra::Unit::new_normalize(axis),
            std::f32::consts::PI,
        )
        .into_inner();
    }
    let cross = f.cross(&t);
    UnitQuat::new_normalize(Quat::new(1.0 + dot, cross.x, cross.y, cross.z)).into_inner()
}

/// Analytical Law-of-Cosines 2-bone IK solver operating in model space and writing local rotations.
pub fn solve_two_bone_ik(
    skeleton: &SkeletonAsset,
    pose: &AnimationPose,
    input: &TwoBoneIkInput,
) -> AnimationPose {
    let w = input.weight.clamp(0.0, 1.0);
    if w <= 1e-5 {
        return pose.clone();
    }
    let (models, _) = skeleton.evaluate_skin_matrices(pose);
    let (Some(m_r), Some(m_m), Some(m_e)) = (
        models.get(input.root_idx),
        models.get(input.mid_idx),
        models.get(input.end_idx),
    ) else {
        return pose.clone();
    };
    let p_r = mat_pos(m_r);
    let p_m = mat_pos(m_m);
    let p_e = mat_pos(m_e);
    let len_a = (p_m - p_r).magnitude().max(1e-4);
    let len_b = (p_e - p_m).magnitude().max(1e-4);
    let to_target = input.target_model_pos - p_r;
    let d_raw = to_target.magnitude();
    if d_raw <= 1e-5 {
        return pose.clone();
    }
    let min_d = (len_a - len_b).abs() + 1e-4;
    let max_d = len_a + len_b - 1e-4;
    let d = d_raw.clamp(min_d, max_d);
    let t_dir = to_target / d_raw;

    let mut pole_ortho = input.pole_dir_model - t_dir * input.pole_dir_model.dot(&t_dir);
    if pole_ortho.magnitude_squared() <= 1e-6 {
        pole_ortho = (p_m - p_r) - t_dir * (p_m - p_r).dot(&t_dir);
    }
    if pole_ortho.magnitude_squared() <= 1e-6 {
        pole_ortho = Vec3::z();
    }
    let bend_dir = safe_normalize(&pole_ortho);

    let cos_alpha = ((len_a * len_a + d * d - len_b * len_b) / (2.0 * len_a * d)).clamp(-1.0, 1.0);
    let sin_alpha = (1.0 - cos_alpha * cos_alpha).max(0.0).sqrt();
    let p_m_des = p_r + t_dir * (len_a * cos_alpha) + bend_dir * (len_a * sin_alpha);

    let cur_root_model_q = mat_rot(m_r);
    let q_delta_r = shortest_arc_quat(p_m - p_r, p_m_des - p_r);
    let new_root_model_q = UnitQuat::new_normalize(q_delta_r * cur_root_model_q).into_inner();
    let parent_r_q = skeleton.bones[input.root_idx]
        .parent_index
        .and_then(|pi| models.get(pi))
        .map(mat_rot)
        .unwrap_or_else(Quat::identity);
    let new_root_local_q =
        UnitQuat::new_normalize(parent_r_q.conjugate() * new_root_model_q).into_inner();

    let mut out = pose.clone();
    out.local_transforms[input.root_idx].rotation = slerp_shortest_arc(
        pose.local_transforms[input.root_idx].rotation,
        new_root_local_q,
        w,
    );

    // Recompute model matrices with solved root, then solve mid bone to touch target.
    let (models2, _) = skeleton.evaluate_skin_matrices(&out);
    let p_m2 = mat_pos(&models2[input.mid_idx]);
    let p_e2 = mat_pos(&models2[input.end_idx]);
    let target_clamped = p_r + t_dir * d;
    let q_delta_m = shortest_arc_quat(p_e2 - p_m2, target_clamped - p_m2);
    let cur_mid_model_q = mat_rot(&models2[input.mid_idx]);
    let new_mid_model_q = UnitQuat::new_normalize(q_delta_m * cur_mid_model_q).into_inner();
    let parent_m_q = skeleton.bones[input.mid_idx]
        .parent_index
        .and_then(|pi| models2.get(pi))
        .map(mat_rot)
        .unwrap_or_else(Quat::identity);
    let new_mid_local_q =
        UnitQuat::new_normalize(parent_m_q.conjugate() * new_mid_model_q).into_inner();
    out.local_transforms[input.mid_idx].rotation = slerp_shortest_arc(
        pose.local_transforms[input.mid_idx].rotation,
        new_mid_local_q,
        w,
    );
    out
}

/// Projects the foot joint vertically onto `ground_y + foot_offset_y` using 2-bone IK.
#[allow(clippy::too_many_arguments)]
pub fn solve_foot_ground_ik(
    skeleton: &SkeletonAsset,
    pose: &AnimationPose,
    owner_world: &Mat4,
    chain: [usize; 3],
    pole_dir_model: Vec3,
    ground_y: f32,
    foot_offset_y: f32,
    weight: f32,
) -> AnimationPose {
    let (models, _) = skeleton.evaluate_skin_matrices(pose);
    let Some(m_end) = models.get(chain[2]) else {
        return pose.clone();
    };
    let foot_model = mat_pos(m_end);
    let foot_world =
        (*owner_world * Vec4::new(foot_model.x, foot_model.y, foot_model.z, 1.0)).xyz();
    let desired_world = Vec3::new(foot_world.x, ground_y + foot_offset_y, foot_world.z);
    let inv_world = owner_world.try_inverse().unwrap_or_else(Mat4::identity);
    let target_model =
        (inv_world * Vec4::new(desired_world.x, desired_world.y, desired_world.z, 1.0)).xyz();
    solve_two_bone_ik(
        skeleton,
        pose,
        &TwoBoneIkInput {
            root_idx: chain[0],
            mid_idx: chain[1],
            end_idx: chain[2],
            target_model_pos: target_model,
            pole_dir_model,
            weight,
        },
    )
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

/// Applies yaw/pitch clamped aim offset rotated onto `bone_idx`, faded cleanly behind the actor.
#[allow(clippy::too_many_arguments)]
pub fn apply_aim_offset_ik(
    skeleton: &SkeletonAsset,
    pose: &AnimationPose,
    bone_idx: usize,
    character_forward: Vec3,
    to_target: Vec3,
    max_yaw_rad: f32,
    max_pitch_rad: f32,
    weight: f32,
) -> AnimationPose {
    let w = attenuate_aim_rear_hemisphere(character_forward, to_target, weight);
    if w <= 1e-5 || bone_idx >= pose.local_transforms.len() || bone_idx >= skeleton.bones.len() {
        return pose.clone();
    }
    let f = safe_normalize(&character_forward);
    let t = safe_normalize(&to_target);
    let yaw_f = f.x.atan2(f.z);
    let yaw_t = t.x.atan2(t.z);
    let yaw = core_math::normalized_diff_radian(yaw_f, yaw_t).clamp(-max_yaw_rad, max_yaw_rad);
    let pitch = (t.y.asin() - f.y.asin()).clamp(-max_pitch_rad, max_pitch_rad);
    let q_aim = core_math::euler_yzx_to_quaternion(pitch * w, yaw * w, 0.0).into_inner();
    let mut out = pose.clone();
    out.local_transforms[bone_idx].rotation =
        UnitQuat::new_normalize(out.local_transforms[bone_idx].rotation * q_aim).into_inner();
    out
}
