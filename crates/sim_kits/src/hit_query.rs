//! 3D bone-capsule overlap & weapon-socket swept hit queries (`Phase 8-C`).

use crate::physics::{BoneCapsuleHitbox, closest_points_segments_dist_sq};
use core_ids::EntityId;
use core_math::{Mat4, Vec3, Vec4, safe_normalize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capsule3d {
    pub start: Vec3,
    pub end: Vec3,
    pub radius: f32,
}

/// Per-swing duplicate-hit filter guaranteeing one registration per target entity.
#[derive(Clone, Debug, Default)]
pub struct HitFilterSet {
    already_hit: BTreeSet<EntityId>,
}

impl HitFilterSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.already_hit.clear();
    }

    pub fn try_register_hit(&mut self, entity: EntityId) -> bool {
        self.already_hit.insert(entity)
    }

    pub fn contains(&self, entity: EntityId) -> bool {
        self.already_hit.contains(&entity)
    }

    pub fn len(&self) -> usize {
        self.already_hit.len()
    }

    pub fn is_empty(&self) -> bool {
        self.already_hit.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitQueryResult {
    pub target: EntityId,
    pub bone_name: String,
    pub hit_point: Vec3,
    pub hit_normal: Vec3,
    pub sweep_t: f32,
}

/// Returns `Some((hit_point, hit_normal))` if capsules `a` and `b` overlap.
pub fn capsule_vs_capsule_overlap(a: &Capsule3d, b: &Capsule3d) -> Option<(Vec3, Vec3)> {
    let (dist_sq, s, t) = closest_points_segments_dist_sq(a.start, a.end, b.start, b.end);
    let r_sum = a.radius.max(0.0) + b.radius.max(0.0);
    if dist_sq <= r_sum * r_sum {
        let pa = a.start + (a.end - a.start) * s;
        let pb = b.start + (b.end - b.start) * t;
        let normal = safe_normalize(&(pa - pb));
        let n = if normal.magnitude_squared() > 1e-6 {
            normal
        } else {
            Vec3::y()
        };
        Some(((pa + pb) * 0.5, n))
    } else {
        None
    }
}

/// Builds a world-space weapon capsule directly from a dynamic `hand_r_weapon` socket matrix.
pub fn weapon_capsule_from_socket_matrix(
    socket_world: &Mat4,
    blade_start_local: Vec3,
    blade_end_local: Vec3,
    radius: f32,
) -> Capsule3d {
    let s = (*socket_world
        * Vec4::new(
            blade_start_local.x,
            blade_start_local.y,
            blade_start_local.z,
            1.0,
        ))
    .xyz();
    let e = (*socket_world
        * Vec4::new(blade_end_local.x, blade_end_local.y, blade_end_local.z, 1.0))
    .xyz();
    Capsule3d {
        start: s,
        end: e,
        radius,
    }
}

/// Sub-stepped weapon capsule sweep against enemy `BoneCapsuleHitbox` hurtboxes.
pub fn sweep_weapon_capsule(
    prev_cap: &Capsule3d,
    curr_cap: &Capsule3d,
    hurtboxes: &[BoneCapsuleHitbox],
    attacker: EntityId,
    filter: &mut HitFilterSet,
    substeps: u32,
) -> Vec<HitQueryResult> {
    let steps = substeps.max(1);
    let mut hits = Vec::new();
    for i in 0..=steps {
        let alpha = i as f32 / steps as f32;
        let cap = Capsule3d {
            start: prev_cap.start + (curr_cap.start - prev_cap.start) * alpha,
            end: prev_cap.end + (curr_cap.end - prev_cap.end) * alpha,
            radius: prev_cap.radius + (curr_cap.radius - prev_cap.radius) * alpha,
        };
        for hb in hurtboxes {
            if hb.entity == attacker || filter.contains(hb.entity) {
                continue;
            }
            let target_cap = Capsule3d {
                start: hb.start,
                end: hb.end,
                radius: hb.radius,
            };
            if let Some((pt, normal)) = capsule_vs_capsule_overlap(&cap, &target_cap)
                && filter.try_register_hit(hb.entity)
            {
                hits.push(HitQueryResult {
                    target: hb.entity,
                    bone_name: hb.bone_name.clone(),
                    hit_point: pt,
                    hit_normal: normal,
                    sweep_t: alpha,
                });
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swept_weapon_capsule_hits_once_and_filters_duplicates() {
        let attacker = EntityId::new(1, 1);
        let enemy = EntityId::new(2, 1);
        let hurtboxes = vec![BoneCapsuleHitbox {
            entity: enemy,
            bone_name: "chest".to_owned(),
            start: Vec3::new(0.0, 0.8, 1.5),
            end: Vec3::new(0.0, 1.6, 1.5),
            radius: 0.3,
        }];
        let prev = Capsule3d {
            start: Vec3::new(-1.2, 1.2, 1.4),
            end: Vec3::new(-1.2, 1.2, 2.0),
            radius: 0.15,
        };
        let curr = Capsule3d {
            start: Vec3::new(1.2, 1.2, 1.4),
            end: Vec3::new(1.2, 1.2, 2.0),
            radius: 0.15,
        };
        let mut filter = HitFilterSet::new();
        let hits = sweep_weapon_capsule(&prev, &curr, &hurtboxes, attacker, &mut filter, 8);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].target, enemy);
        let dup = sweep_weapon_capsule(&prev, &curr, &hurtboxes, attacker, &mut filter, 8);
        assert!(dup.is_empty());
    }
}
