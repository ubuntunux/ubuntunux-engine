//! Binned Surface-Area-Heuristic (SAH) layered AABB BVH (`Phase 8-C`).
//!
//! Pure CPU, `unsafe_code = "forbid"`, deterministic left/right ordering.

use core_ids::EntityId;
use core_math::{Aabb, Vec3, safe_normalize};

pub const LAYER_DEFAULT: u32 = 1 << 0;
pub const LAYER_CAMERA_COLLISION: u32 = 1 << 1;
pub const LAYER_HITBOX: u32 = 1 << 2;
pub const LAYER_RAGDOLL: u32 = 1 << 3;
pub const LAYER_ALL: u32 = u32::MAX;

const SAH_BINS: usize = 8;
const MAX_LEAF_SIZE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollisionVolume {
    pub entity: EntityId,
    pub aabb: Aabb,
    pub layer_mask: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub entity: EntityId,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

#[derive(Clone, Copy, Debug)]
struct BvhNode {
    bounds: Aabb,
    layer_union: u32,
    left_or_start: usize,
    right_or_count: usize,
    is_leaf: bool,
}

fn union_aabb(a: &Aabb, b: &Aabb) -> Aabb {
    Aabb {
        min: Vec3::new(
            a.min.x.min(b.min.x),
            a.min.y.min(b.min.y),
            a.min.z.min(b.min.z),
        ),
        max: Vec3::new(
            a.max.x.max(b.max.x),
            a.max.y.max(b.max.y),
            a.max.z.max(b.max.z),
        ),
    }
}

fn empty_aabb() -> Aabb {
    Aabb {
        min: Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
        max: Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
    }
}

fn surface_area(a: &Aabb) -> f32 {
    let e = a.max - a.min;
    if e.x < 0.0 || e.y < 0.0 || e.z < 0.0 {
        0.0
    } else {
        2.0 * (e.x * e.y + e.y * e.z + e.z * e.x)
    }
}

fn axis_val(v: Vec3, axis: usize) -> f32 {
    match axis {
        0 => v.x,
        1 => v.y,
        _ => v.z,
    }
}

/// Deterministic layered binned-SAH AABB BVH (CPU authority, zero GPU dependency).
#[derive(Clone, Debug, Default)]
pub struct CollisionBvh {
    volumes: Vec<CollisionVolume>,
    indices: Vec<usize>,
    nodes: Vec<BvhNode>,
}

impl CollisionBvh {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.volumes.clear();
        self.indices.clear();
        self.nodes.clear();
    }

    pub fn insert(&mut self, entity: EntityId, aabb: Aabb, layer_mask: u32) {
        self.volumes.push(CollisionVolume {
            entity,
            aabb,
            layer_mask,
        });
        self.nodes.clear(); // mark tree dirty until rebuild_sah()
    }

    pub fn volumes(&self) -> &[CollisionVolume] {
        &self.volumes
    }

    pub fn volume_count(&self) -> usize {
        self.volumes.len()
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Rebuilds the binary SAH tree across 8 bins on all 3 axes.
    pub fn rebuild_sah(&mut self) {
        self.nodes.clear();
        self.indices = (0..self.volumes.len()).collect();
        if self.volumes.is_empty() {
            return;
        }
        let n = self.indices.len();
        self.build_node(0, n);
    }

    fn build_node(&mut self, start: usize, count: usize) -> usize {
        let node_idx = self.nodes.len();
        let mut bounds = empty_aabb();
        let mut centroid_bounds = empty_aabb();
        let mut layer_union = 0u32;
        for &vi in &self.indices[start..start + count] {
            let v = &self.volumes[vi];
            bounds = union_aabb(&bounds, &v.aabb);
            let c = v.aabb.center();
            centroid_bounds = union_aabb(&centroid_bounds, &Aabb::new(c, c));
            layer_union |= v.layer_mask;
        }
        self.nodes.push(BvhNode {
            bounds,
            layer_union,
            left_or_start: start,
            right_or_count: count,
            is_leaf: true,
        });

        if count <= MAX_LEAF_SIZE {
            return node_idx;
        }

        let parent_area = surface_area(&bounds).max(1e-6);
        let mut best_cost = count as f32;
        let mut best_axis = 0usize;
        let mut best_split_pos = 0.0_f32;
        let mut found_split = false;

        for axis in 0..3 {
            let cmin = axis_val(centroid_bounds.min, axis);
            let cmax = axis_val(centroid_bounds.max, axis);
            let span = cmax - cmin;
            if span <= 1e-5 {
                continue;
            }
            let mut bin_bounds = [empty_aabb(); SAH_BINS];
            let mut bin_counts = [0usize; SAH_BINS];
            for &vi in &self.indices[start..start + count] {
                let c = axis_val(self.volumes[vi].aabb.center(), axis);
                let mut bi = (((c - cmin) / span) * SAH_BINS as f32) as usize;
                if bi >= SAH_BINS {
                    bi = SAH_BINS - 1;
                }
                bin_bounds[bi] = union_aabb(&bin_bounds[bi], &self.volumes[vi].aabb);
                bin_counts[bi] += 1;
            }
            for split in 1..SAH_BINS {
                let mut lb = empty_aabb();
                let mut rb = empty_aabb();
                let mut lc = 0usize;
                let mut rc = 0usize;
                for i in 0..split {
                    if bin_counts[i] > 0 {
                        lb = union_aabb(&lb, &bin_bounds[i]);
                        lc += bin_counts[i];
                    }
                }
                for i in split..SAH_BINS {
                    if bin_counts[i] > 0 {
                        rb = union_aabb(&rb, &bin_bounds[i]);
                        rc += bin_counts[i];
                    }
                }
                if lc == 0 || rc == 0 {
                    continue;
                }
                let cost = 1.0
                    + (surface_area(&lb) * lc as f32 + surface_area(&rb) * rc as f32) / parent_area;
                if cost < best_cost {
                    best_cost = cost;
                    best_axis = axis;
                    best_split_pos = cmin + span * (split as f32 / SAH_BINS as f32);
                    found_split = true;
                }
            }
        }

        if !found_split {
            return node_idx;
        }

        let slice = &mut self.indices[start..start + count];
        let mut mid = 0usize;
        for i in 0..slice.len() {
            if axis_val(self.volumes[slice[i]].aabb.center(), best_axis) < best_split_pos {
                slice.swap(i, mid);
                mid += 1;
            }
        }
        if mid == 0 || mid == count {
            mid = count / 2;
        }

        let left = self.build_node(start, mid);
        let right = self.build_node(start + mid, count - mid);
        self.nodes[node_idx].left_or_start = left;
        self.nodes[node_idx].right_or_count = right;
        self.nodes[node_idx].is_leaf = false;
        node_idx
    }

    /// Raycasts against volumes matching `mask`, returning nearest hit within `max_dist`.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32, mask: u32) -> Option<RayHit> {
        self.raycast_with_stats(origin, dir, max_dist, mask).0
    }

    /// Raycasts using the SAH tree (or linear fallback if dirty), returning `(hit, nodes_visited)`.
    pub fn raycast_with_stats(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_dist: f32,
        mask: u32,
    ) -> (Option<RayHit>, usize) {
        let ndir = safe_normalize(&dir);
        let mut best: Option<RayHit> = None;
        let mut visited = 0usize;
        if self.nodes.is_empty() {
            for vol in &self.volumes {
                visited += 1;
                if vol.layer_mask & mask == 0 {
                    continue;
                }
                if let Some((t, normal)) = intersect_ray_aabb(origin, ndir, &vol.aabb)
                    && t >= 0.0
                    && t <= max_dist
                    && best.map(|b| t < b.distance).unwrap_or(true)
                {
                    best = Some(RayHit {
                        entity: vol.entity,
                        distance: t,
                        point: origin + ndir * t,
                        normal,
                    });
                }
            }
            return (best, visited);
        }

        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let node = &self.nodes[ni];
            visited += 1;
            if node.layer_union & mask == 0 {
                continue;
            }
            let Some((nt, _)) = intersect_ray_aabb(origin, ndir, &node.bounds) else {
                continue;
            };
            let limit = best.map(|b| b.distance).unwrap_or(max_dist);
            if nt > limit {
                continue;
            }
            if node.is_leaf {
                for &vi in
                    &self.indices[node.left_or_start..node.left_or_start + node.right_or_count]
                {
                    let vol = &self.volumes[vi];
                    if vol.layer_mask & mask == 0 {
                        continue;
                    }
                    if let Some((t, normal)) = intersect_ray_aabb(origin, ndir, &vol.aabb)
                        && t >= 0.0
                        && t <= max_dist
                        && best.map(|b| t < b.distance).unwrap_or(true)
                    {
                        best = Some(RayHit {
                            entity: vol.entity,
                            distance: t,
                            point: origin + ndir * t,
                            normal,
                        });
                    }
                }
            } else {
                let l_idx = node.left_or_start;
                let r_idx = node.right_or_count;
                let tl = intersect_ray_aabb(origin, ndir, &self.nodes[l_idx].bounds)
                    .map(|(t, _)| t)
                    .unwrap_or(f32::INFINITY);
                let tr = intersect_ray_aabb(origin, ndir, &self.nodes[r_idx].bounds)
                    .map(|(t, _)| t)
                    .unwrap_or(f32::INFINITY);
                if tl <= tr {
                    if tr <= limit {
                        stack.push(r_idx);
                    }
                    if tl <= limit {
                        stack.push(l_idx);
                    }
                } else {
                    if tl <= limit {
                        stack.push(l_idx);
                    }
                    if tr <= limit {
                        stack.push(r_idx);
                    }
                }
            }
        }
        (best, visited)
    }

    pub fn aabb_overlap(&self, query: &Aabb, mask: u32) -> Vec<CollisionVolume> {
        let mut out = Vec::new();
        if self.nodes.is_empty() {
            for vol in &self.volumes {
                if vol.layer_mask & mask != 0 && aabbs_overlap(&vol.aabb, query) {
                    out.push(*vol);
                }
            }
            return out;
        }
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let node = &self.nodes[ni];
            if node.layer_union & mask == 0 || !aabbs_overlap(&node.bounds, query) {
                continue;
            }
            if node.is_leaf {
                for &vi in
                    &self.indices[node.left_or_start..node.left_or_start + node.right_or_count]
                {
                    let vol = &self.volumes[vi];
                    if vol.layer_mask & mask != 0 && aabbs_overlap(&vol.aabb, query) {
                        out.push(*vol);
                    }
                }
            } else {
                stack.push(node.left_or_start);
                stack.push(node.right_or_count);
            }
        }
        out
    }

    pub fn sphere_overlap(&self, center: Vec3, radius: f32, mask: u32) -> Vec<EntityId> {
        let r = Vec3::new(radius, radius, radius);
        let q = Aabb::new(center - r, center + r);
        let r_sq = radius * radius;
        let mut hits: Vec<EntityId> = self
            .aabb_overlap(&q, mask)
            .into_iter()
            .filter(|v| {
                let cx = center.x.clamp(v.aabb.min.x, v.aabb.max.x);
                let cy = center.y.clamp(v.aabb.min.y, v.aabb.max.y);
                let cz = center.z.clamp(v.aabb.min.z, v.aabb.max.z);
                let (dx, dy, dz) = (center.x - cx, center.y - cy, center.z - cz);
                dx * dx + dy * dy + dz * dz <= r_sq
            })
            .map(|v| v.entity)
            .collect();
        hits.sort();
        hits.dedup();
        hits
    }
}

fn aabbs_overlap(a: &Aabb, b: &Aabb) -> bool {
    a.min.x <= b.max.x
        && a.max.x >= b.min.x
        && a.min.y <= b.max.y
        && a.max.y >= b.min.y
        && a.min.z <= b.max.z
        && a.max.z >= b.min.z
}

fn intersect_ray_aabb(origin: Vec3, dir: Vec3, aabb: &Aabb) -> Option<(f32, Vec3)> {
    let mut tmin = f32::NEG_INFINITY;
    let mut tmax = f32::INFINITY;
    let mut hit_normal = Vec3::new(0.0, 1.0, 0.0);

    for axis in 0..3 {
        let (o, d, mn, mx) = match axis {
            0 => (origin.x, dir.x, aabb.min.x, aabb.max.x),
            1 => (origin.y, dir.y, aabb.min.y, aabb.max.y),
            _ => (origin.z, dir.z, aabb.min.z, aabb.max.z),
        };
        if d.abs() < 1e-6 {
            if o < mn || o > mx {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t1 = (mn - o) * inv;
            let mut t2 = (mx - o) * inv;
            let mut n_sign = -1.0_f32;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
                n_sign = 1.0;
            }
            if t1 > tmin {
                tmin = t1;
                hit_normal = match axis {
                    0 => Vec3::new(n_sign, 0.0, 0.0),
                    1 => Vec3::new(0.0, n_sign, 0.0),
                    _ => Vec3::new(0.0, 0.0, n_sign),
                };
            }
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    (tmax >= 0.0).then_some((tmin.max(0.0), hit_normal))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sah_bvh_matches_bruteforce_and_prunes_nodes() {
        let mut bvh = CollisionBvh::new();
        for i in 0..512u32 {
            let x = (i % 16) as f32 * 3.0;
            let z = (i / 16) as f32 * 3.0;
            bvh.insert(
                EntityId::new(i, 1),
                Aabb::new(Vec3::new(x, 0.0, z), Vec3::new(x + 1.0, 2.0, z + 1.0)),
                LAYER_DEFAULT,
            );
        }
        let origin = Vec3::new(-2.0, 1.0, 24.5);
        let dir = Vec3::new(1.0, 0.0, 0.0);
        let (lin_hit, lin_visited) = bvh.raycast_with_stats(origin, dir, 100.0, LAYER_DEFAULT);
        bvh.rebuild_sah();
        assert!(bvh.node_count() > 64);
        let (sah_hit, sah_visited) = bvh.raycast_with_stats(origin, dir, 100.0, LAYER_DEFAULT);
        assert_eq!(lin_hit, sah_hit);
        assert!(
            sah_visited < 96 && sah_visited < lin_visited / 5,
            "expected SAH pruning: sah={sah_visited}, lin={lin_visited}"
        );
    }
}
