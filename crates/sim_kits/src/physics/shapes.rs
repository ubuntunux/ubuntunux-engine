//! Compound collision shape builders for `rapier3d 0.36` (`Phase 8-C`).

use crate::physics::{lh_to_rh_polar, lh_to_rh_quat};
use core_math::{Aabb, Transform, Vec3};
use rapier3d::prelude::{ColliderBuilder, Pose};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum ColliderShape {
    Box { half_extents: Vec3 },
    Sphere { radius: f32 },
    CapsuleY { half_height: f32, radius: f32 },
    ConvexHull { points: Vec<Vec3> },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompoundCollider {
    pub parts: Vec<(Transform, ColliderShape)>,
}

impl CompoundCollider {
    pub fn world_aabb(&self, world: &Transform) -> Aabb {
        let mut pts = Vec::new();
        for (local, shape) in &self.parts {
            let m = world.to_matrix() * local.to_matrix();
            let he = match shape {
                ColliderShape::Box { half_extents } => *half_extents,
                ColliderShape::Sphere { radius } => Vec3::new(*radius, *radius, *radius),
                ColliderShape::CapsuleY {
                    half_height,
                    radius,
                } => Vec3::new(*radius, *half_height + *radius, *radius),
                ColliderShape::ConvexHull { points } => {
                    for p in points {
                        let wp = (m * nalgebra::Vector4::new(p.x, p.y, p.z, 1.0)).xyz();
                        pts.push([wp.x, wp.y, wp.z]);
                    }
                    continue;
                }
            };
            for sx in [-1.0, 1.0] {
                for sy in [-1.0, 1.0] {
                    for sz in [-1.0, 1.0] {
                        let wp = (m * nalgebra::Vector4::new(sx * he.x, sy * he.y, sz * he.z, 1.0))
                            .xyz();
                        pts.push([wp.x, wp.y, wp.z]);
                    }
                }
            }
        }
        if pts.is_empty() {
            Aabb::UNIT
        } else {
            Aabb::from_points(&pts)
        }
    }
}

pub(crate) fn build_rapier_collider(
    shape: &ColliderShape,
    local: &Transform,
    friction: f32,
    restitution: f32,
) -> ColliderBuilder {
    let base = match shape {
        ColliderShape::Box { half_extents } => ColliderBuilder::cuboid(
            half_extents.x.max(0.02),
            half_extents.y.max(0.02),
            half_extents.z.max(0.02),
        ),
        ColliderShape::Sphere { radius } => ColliderBuilder::ball(radius.max(0.02)),
        ColliderShape::CapsuleY {
            half_height,
            radius,
        } => ColliderBuilder::capsule_y(half_height.max(0.02), radius.max(0.02)),
        ColliderShape::ConvexHull { points } => {
            let rh: Vec<_> = points.iter().copied().map(lh_to_rh_polar).collect();
            ColliderBuilder::convex_hull(&rh).unwrap_or_else(|| ColliderBuilder::ball(0.25))
        }
    };
    let pose = Pose::from_parts(
        lh_to_rh_polar(local.position),
        lh_to_rh_quat(local.rotation),
    );
    base.position(pose)
        .friction(friction)
        .restitution(restitution)
}
