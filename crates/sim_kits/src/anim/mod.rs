//! Layer 1 deterministic skeletal animation framework (`Phase 8-B`).
//!
//! Pure CPU, `unsafe_code = "forbid"`, zero GPU/IO/OS-clock dependencies.

pub mod blend;
pub mod clip;
pub mod ik;
pub mod layer_mask;
pub mod notify;
pub mod root_motion;
pub mod skeleton;

pub use blend::{BlendSpace1D, BlendSpace2D, CrossfadeState};
pub use clip::{AnimChannel, AnimClip, AnimClipPlayer, sample_clip_at, wrap_clip_time};
pub use ik::{
    TwoBoneIkInput, apply_aim_offset_ik, attenuate_aim_rear_hemisphere, solve_foot_ground_ik,
    solve_two_bone_ik,
};
pub use layer_mask::{
    BoneLayerMask, apply_additive_layer, apply_masked_override, blend_upper_lower_body,
};
pub use notify::{AnimNotifyEvent, AnimNotifyKind, collect_anim_notifies};
pub use root_motion::{
    RootMotionDelta, extract_root_motion_delta, measure_foot_skate_cm_per_sec, strip_root_motion_xz,
};
pub use skeleton::{
    AnimationPose, BoneDef, BoneSocketDef, MAX_SKIN_BONES, MasterPoseSync, SkeletonAsset,
    SocketAttachment, evaluate_socket_world_matrix, slerp_shortest_arc, yaw_quat,
};

#[cfg(test)]
mod tests {
    use super::*;
    use core_math::{Mat4, Transform, Vec3};
    use core_schema::AnimEventMarker;

    fn test_rig() -> SkeletonAsset {
        let mk = |name: &str, parent: Option<usize>, pos: Vec3, upper: bool| BoneDef {
            name: name.to_owned(),
            parent_index: parent,
            rest_local: Transform::from_position(pos),
            inverse_bind: Mat4::identity().data.0,
            is_upper_body: upper,
        };
        SkeletonAsset::from_bones(
            "rig",
            vec![
                mk("root", None, Vec3::zeros(), false),
                mk("spine", Some(0), Vec3::new(0.0, 0.9, 0.0), true),
                mk("arm_r", Some(1), Vec3::new(0.3, 0.4, 0.0), true),
                mk("thigh_l", Some(0), Vec3::new(-0.15, 0.85, 0.0), false),
                mk("shin_l", Some(3), Vec3::new(0.0, -0.45, 0.0), false),
                mk("foot_l", Some(4), Vec3::new(0.0, -0.40, 0.0), false),
            ],
        )
    }

    #[test]
    fn sampler_blend_root_motion_notify_and_ik_work_deterministically() {
        let skel = test_rig();
        let walk = AnimClip {
            clip_id: "walk".to_owned(),
            duration_sec: 1.0,
            fps: 60.0,
            looping: true,
            root_bone: Some("root".to_owned()),
            channels: vec![AnimChannel {
                bone_name: "root".to_owned(),
                times_sec: vec![0.0, 1.0],
                translations: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 2.0]],
                rotations: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]],
                scales: vec![[1.0, 1.0, 1.0], [1.0, 1.0, 1.0]],
            }],
            markers: vec![
                AnimEventMarker {
                    name: "step".to_owned(),
                    tag: "step".to_owned(),
                    time_sec: 0.5,
                    duration_sec: 0.0,
                },
                AnimEventMarker {
                    name: "hit".to_owned(),
                    tag: "hit".to_owned(),
                    time_sec: 0.2,
                    duration_sec: 0.3,
                },
            ],
        };
        let p_mid = sample_clip_at(&skel, &walk, 0.5);
        assert!((p_mid.local_transforms[0].position.z - 1.0).abs() < 1e-4);

        // Root motion across loop wrap.
        let rm = extract_root_motion_delta(&skel, &walk, 0.9, 0.1, true);
        assert!((rm.translation_delta.z - 0.4).abs() < 1e-3);

        // Notifies: trigger + range enter/exit.
        let ev_enter = collect_anim_notifies(&walk.markers, 0.15, 0.25, 1.0, false);
        assert!(
            ev_enter
                .iter()
                .any(|e| e.kind == AnimNotifyKind::RangeEnter)
        );
        let ev_trig = collect_anim_notifies(&walk.markers, 0.45, 0.55, 1.0, false);
        assert!(ev_trig.iter().any(|e| e.kind == AnimNotifyKind::Trigger));
        assert!(ev_trig.iter().any(|e| e.kind == AnimNotifyKind::RangeExit));

        // 2-bone IK reaches target within < 0.015 m.
        let target = Vec3::new(-0.15, 0.25, 0.25);
        let ik_pose = solve_two_bone_ik(
            &skel,
            &skel.rest_pose(),
            &TwoBoneIkInput {
                root_idx: 3,
                mid_idx: 4,
                end_idx: 5,
                target_model_pos: target,
                pole_dir_model: Vec3::new(0.0, 0.0, 1.0),
                weight: 1.0,
            },
        );
        let (models, _) = skel.evaluate_skin_matrices(&ik_pose);
        let solved = Vec3::new(models[5][(0, 3)], models[5][(1, 3)], models[5][(2, 3)]);
        assert!(
            (solved - target).magnitude() < 0.015,
            "IK error too large: {solved:?} vs {target:?}"
        );

        // Rear-hemisphere aim attenuation & foot skate.
        assert_eq!(
            attenuate_aim_rear_hemisphere(Vec3::z(), -Vec3::z(), 1.0),
            0.0
        );
        let skate = measure_foot_skate_cm_per_sec(
            &[Vec3::zeros(), Vec3::new(0.0, 0.0, 0.001)],
            &[true, true],
            1.0 / 60.0,
        );
        assert!(skate < 10.0);
    }
}
