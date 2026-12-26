use core_ids::AssetGuid;
use core_math::{Aabb, Transform, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Metadata attached to spawned actors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActorMeta {
    pub name: String,
    pub archetype: Option<AssetGuid>,
}

/// Previous fixed-tick transform used for frame interpolation and motion vectors.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PrevTransform(pub Transform);

/// Simple kinematic velocity integrated during `SimWorld::step()`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LinearVelocity {
    #[schemars(with = "[f32; 3]")]
    pub linear: Vec3,
    pub yaw_rate_rad_per_sec: f32,
}

impl Default for LinearVelocity {
    fn default() -> Self {
        Self {
            linear: Vec3::zeros(),
            yaw_rate_rad_per_sec: 0.0,
        }
    }
}

/// Renderable mesh + material binding extracted into `RenderFramePacket`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RenderMeshBinding {
    pub mesh: AssetGuid,
    pub material: AssetGuid,
    pub local_aabb: Aabb,
    pub transparent: bool,
}
