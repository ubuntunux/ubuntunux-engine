//! Deterministic root-motion delta extraction & planted-foot skate measurement (`Phase 8-B`).

use crate::anim::clip::{AnimClip, sample_clip_at};
use crate::anim::skeleton::{AnimationPose, SkeletonAsset};
use core_math::{Vec3, normalized_diff_radian, quaternion_to_euler_yzx};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RootMotionDelta {
    pub translation_delta: Vec3,
    pub yaw_delta_rad: f32,
}

fn root_yaw_of(pose: &AnimationPose, idx: usize) -> f32 {
    let q = core_math::UnitQuat::new_normalize(pose.local_transforms[idx].rotation);
    quaternion_to_euler_yzx(&q).y
}

/// Extracts root bone translation & yaw delta across `[prev_time_sec..curr_time_sec]`,
/// seamlessly summing across the clip seam when `wrapped == true`.
pub fn extract_root_motion_delta(
    skeleton: &SkeletonAsset,
    clip: &AnimClip,
    prev_time_sec: f32,
    curr_time_sec: f32,
    wrapped: bool,
) -> RootMotionDelta {
    let root_name = clip.root_bone.as_deref().unwrap_or("root");
    let Some(root_idx) = skeleton.find_bone(root_name) else {
        return RootMotionDelta::default();
    };
    let p_prev = sample_clip_at(skeleton, clip, prev_time_sec);
    let p_curr = sample_clip_at(skeleton, clip, curr_time_sec);
    if wrapped && clip.duration_sec > 1e-6 {
        let p_end = sample_clip_at(skeleton, clip, clip.duration_sec - 1e-5);
        let p_start = sample_clip_at(skeleton, clip, 0.0);
        let d_pos = (p_end.local_transforms[root_idx].position
            - p_prev.local_transforms[root_idx].position)
            + (p_curr.local_transforms[root_idx].position
                - p_start.local_transforms[root_idx].position);
        let d_yaw = normalized_diff_radian(
            root_yaw_of(&p_prev, root_idx),
            root_yaw_of(&p_end, root_idx),
        ) + normalized_diff_radian(
            root_yaw_of(&p_start, root_idx),
            root_yaw_of(&p_curr, root_idx),
        );
        RootMotionDelta {
            translation_delta: d_pos,
            yaw_delta_rad: d_yaw,
        }
    } else {
        RootMotionDelta {
            translation_delta: p_curr.local_transforms[root_idx].position
                - p_prev.local_transforms[root_idx].position,
            yaw_delta_rad: normalized_diff_radian(
                root_yaw_of(&p_prev, root_idx),
                root_yaw_of(&p_curr, root_idx),
            ),
        }
    }
}

/// Zeros horizontal XZ offset on the root bone so rendered mesh doesn't double-translate.
pub fn strip_root_motion_xz(
    skeleton: &SkeletonAsset,
    pose: &mut AnimationPose,
    root_bone_name: &str,
) {
    if let Some(idx) = skeleton.find_bone(root_bone_name)
        && let Some(tf) = pose.local_transforms.get_mut(idx)
    {
        tf.position.x = skeleton.bones[idx].rest_local.position.x;
        tf.position.z = skeleton.bones[idx].rest_local.position.z;
    }
}

/// Measures mean planted-foot horizontal slide speed in `cm/s` (`ADR-011` `LocomotionFeelReport`).
pub fn measure_foot_skate_cm_per_sec(
    foot_world_positions: &[Vec3],
    grounded_flags: &[bool],
    fixed_dt_sec: f32,
) -> f32 {
    if fixed_dt_sec <= 1e-6 || foot_world_positions.len() < 2 || grounded_flags.len() < 2 {
        return 0.0;
    }
    let mut sum_cm_s = 0.0_f32;
    let mut count = 0u32;
    let n = foot_world_positions.len().min(grounded_flags.len());
    for i in 1..n {
        if grounded_flags[i] && grounded_flags[i - 1] {
            let d = foot_world_positions[i] - foot_world_positions[i - 1];
            let horiz_m = (d.x * d.x + d.z * d.z).sqrt();
            sum_cm_s += (horiz_m / fixed_dt_sec) * 100.0;
            count += 1;
        }
    }
    if count > 0 {
        sum_cm_s / count as f32
    } else {
        0.0
    }
}
