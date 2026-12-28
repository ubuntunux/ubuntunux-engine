//! Bone layer masks, upper/lower-body overrides, and additive pose layers (`Phase 8-B`).

use crate::anim::skeleton::{AnimationPose, SkeletonAsset};
use core_math::UnitQuat;

#[derive(Clone, Debug, PartialEq)]
pub struct BoneLayerMask {
    pub weights: Vec<f32>,
}

impl BoneLayerMask {
    pub fn full_body(skeleton: &SkeletonAsset) -> Self {
        Self {
            weights: vec![1.0; skeleton.bones.len()],
        }
    }

    pub fn upper_body(skeleton: &SkeletonAsset) -> Self {
        Self {
            weights: skeleton
                .bones
                .iter()
                .map(|b| if b.is_upper_body { 1.0 } else { 0.0 })
                .collect(),
        }
    }

    pub fn from_bone_subtree(skeleton: &SkeletonAsset, root_bone_name: &str) -> Self {
        let count = skeleton.bones.len();
        let mut weights = vec![0.0; count];
        let Some(root_idx) = skeleton.find_bone(root_bone_name) else {
            return Self { weights };
        };
        weights[root_idx] = 1.0;
        for i in 0..count {
            if let Some(p) = skeleton.bones[i].parent_index
                && weights.get(p).copied().unwrap_or(0.0) > 0.5
            {
                weights[i] = 1.0;
            }
        }
        Self { weights }
    }
}

/// Blends lower-body and upper-body animation poses using each bone's `is_upper_body` mask.
pub fn blend_upper_lower_body(
    skeleton: &SkeletonAsset,
    lower: &AnimationPose,
    upper: &AnimationPose,
    upper_weight: f32,
) -> AnimationPose {
    let mask = BoneLayerMask::upper_body(skeleton);
    apply_masked_override(lower, upper, &mask, upper_weight)
}

/// Overrides `base` with `overlay` weighted per bone by `mask.weights[i] * weight`.
pub fn apply_masked_override(
    base: &AnimationPose,
    overlay: &AnimationPose,
    mask: &BoneLayerMask,
    weight: f32,
) -> AnimationPose {
    let w_global = weight.clamp(0.0, 1.0);
    let mut out = base.local_transforms.clone();
    for (i, dst) in out.iter_mut().enumerate() {
        let bw = mask.weights.get(i).copied().unwrap_or(0.0) * w_global;
        if bw > 1e-5
            && let Some(ov) = overlay.local_transforms.get(i)
        {
            *dst = dst.lerp(ov, bw.clamp(0.0, 1.0));
        }
    }
    AnimationPose {
        local_transforms: out,
    }
}

/// Applies `(additive - reference)` delta on top of `base`, weighted per bone by `mask * weight`.
pub fn apply_additive_layer(
    base: &AnimationPose,
    additive: &AnimationPose,
    reference: &AnimationPose,
    mask: &BoneLayerMask,
    weight: f32,
) -> AnimationPose {
    let w_global = weight.clamp(0.0, 1.0);
    let mut out = base.local_transforms.clone();
    for (i, dst) in out.iter_mut().enumerate() {
        let bw = (mask.weights.get(i).copied().unwrap_or(0.0) * w_global).clamp(0.0, 1.0);
        if bw <= 1e-5 {
            continue;
        }
        let (Some(add), Some(ref_tf)) = (
            additive.local_transforms.get(i),
            reference.local_transforms.get(i),
        ) else {
            continue;
        };
        let pos_delta = (add.position - ref_tf.position) * bw;
        let q_delta = ref_tf.rotation.conjugate() * add.rotation;
        let id = UnitQuat::identity();
        let q_d = UnitQuat::new_normalize(q_delta);
        let q_scaled = id.slerp(&q_d, bw).into_inner();
        let scale_delta = (add.scale - ref_tf.scale) * bw;

        dst.position += pos_delta;
        dst.rotation = UnitQuat::new_normalize(dst.rotation * q_scaled).into_inner();
        dst.scale += scale_delta;
    }
    AnimationPose {
        local_transforms: out,
    }
}
