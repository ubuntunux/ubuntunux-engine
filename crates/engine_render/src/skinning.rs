//! Re-exports pure CPU skeletal animation types from Layer 1 `sim_kits::anim` (`Phase 8-B`)
//! and keeps render-side split face atlas UV helpers.

pub use sim_kits::anim::{
    AnimationPose, BoneDef, BoneSocketDef, MAX_SKIN_BONES, MasterPoseSync, SkeletonAsset,
    SocketAttachment, attenuate_aim_rear_hemisphere, blend_upper_lower_body,
    evaluate_socket_world_matrix, yaw_quat,
};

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
