//! CPU-first spatial authority (`ADR-008`, `ADR-010`):
//! - LOD0 bilinear `HeightField` with cave `Hole Mask`
//! - Layered `CollisionBvh` (`LAYER_DEFAULT`, `LAYER_CAMERA_COLLISION`, `LAYER_HITBOX`, `LAYER_RAGDOLL`)
//! - `ChunkCoord` + `LocalOffset` large-world coordinates (`f64` camera-relative)
//! - `WorldCellStreamer` with predictive cone prefetch & Physics Floor Safety Lock

use core_ids::EntityId;
use core_math::{Aabb, Vec3, safe_normalize};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const LAYER_DEFAULT: u32 = 1 << 0;
pub const LAYER_CAMERA_COLLISION: u32 = 1 << 1;
pub const LAYER_HITBOX: u32 = 1 << 2;
pub const LAYER_RAGDOLL: u32 = 1 << 3;
pub const LAYER_ALL: u32 = u32::MAX;

/// CPU bilinear heightfield matching `cook_3d::HeightFieldSidecar`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HeightField {
    pub width: u32,
    pub height: u32,
    pub cell_size_m: f32,
    pub origin_xz: [f32; 2],
    pub heights: Vec<f32>,
    pub hole_mask: Vec<bool>,
}

impl HeightField {
    pub fn flat(width: u32, height: u32, cell_size_m: f32, base_y: f32) -> Self {
        let w = width.max(2);
        let h = height.max(2);
        let ox = -(w.saturating_sub(1) as f32) * cell_size_m * 0.5;
        let oz = -(h.saturating_sub(1) as f32) * cell_size_m * 0.5;
        let count = (w * h) as usize;
        Self {
            width: w,
            height: h,
            cell_size_m: cell_size_m.max(0.05),
            origin_xz: [ox, oz],
            heights: vec![base_y; count],
            hole_mask: vec![false; count],
        }
    }

    pub fn from_fn<F, H>(
        width: u32,
        height: u32,
        cell_size_m: f32,
        height_fn: F,
        hole_fn: H,
    ) -> Self
    where
        F: Fn(f32, f32) -> f32,
        H: Fn(f32, f32) -> bool,
    {
        let mut hf = Self::flat(width, height, cell_size_m, 0.0);
        for z in 0..hf.height {
            for x in 0..hf.width {
                let wx = hf.origin_xz[0] + x as f32 * hf.cell_size_m;
                let wz = hf.origin_xz[1] + z as f32 * hf.cell_size_m;
                let idx = (z * hf.width + x) as usize;
                hf.heights[idx] = height_fn(wx, wz);
                hf.hole_mask[idx] = hole_fn(wx, wz);
            }
        }
        hf
    }

    /// Samples exact bilinear height at `(x, z)`, returning `None` outside bounds or inside a cave hole.
    pub fn sample_height(&self, x: f32, z: f32) -> Option<f32> {
        let fx = (x - self.origin_xz[0]) / self.cell_size_m;
        let fz = (z - self.origin_xz[1]) / self.cell_size_m;
        if fx < 0.0 || fz < 0.0 {
            return None;
        }
        let max_x = (self.width - 1) as f32;
        let max_z = (self.height - 1) as f32;
        if fx > max_x || fz > max_z {
            return None;
        }
        let x0 = (fx.floor() as u32).min(self.width - 2);
        let z0 = (fz.floor() as u32).min(self.height - 2);
        let tx = (fx - x0 as f32).clamp(0.0, 1.0);
        let tz = (fz - z0 as f32).clamp(0.0, 1.0);
        let idx = |cx: u32, cz: u32| (cz * self.width + cx) as usize;

        if self.hole_mask[idx(x0, z0)]
            || self.hole_mask[idx(x0 + 1, z0)]
            || self.hole_mask[idx(x0, z0 + 1)]
            || self.hole_mask[idx(x0 + 1, z0 + 1)]
        {
            return None;
        }

        let h00 = self.heights[idx(x0, z0)];
        let h10 = self.heights[idx(x0 + 1, z0)];
        let h01 = self.heights[idx(x0, z0 + 1)];
        let h11 = self.heights[idx(x0 + 1, z0 + 1)];
        let hx0 = h00 + (h10 - h00) * tx;
        let hx1 = h01 + (h11 - h01) * tx;
        Some(hx0 + (hx1 - hx0) * tz)
    }

    pub fn sample_normal(&self, x: f32, z: f32) -> Vec3 {
        let eps = self.cell_size_m * 0.5;
        let h_l = self.sample_height(x - eps, z).unwrap_or(0.0);
        let h_r = self.sample_height(x + eps, z).unwrap_or(0.0);
        let h_d = self.sample_height(x, z - eps).unwrap_or(0.0);
        let h_u = self.sample_height(x, z + eps).unwrap_or(0.0);
        safe_normalize(&Vec3::new(h_l - h_r, 2.0 * eps, h_d - h_u))
    }

    pub fn is_hole(&self, gx: u32, gz: u32) -> bool {
        if gx >= self.width || gz >= self.height {
            return true;
        }
        self.hole_mask[(gz * self.width + gx) as usize]
    }
}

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

/// Deterministic layered AABB collision structure (CPU authority, zero GPU dependency).
#[derive(Clone, Debug, Default)]
pub struct CollisionBvh {
    volumes: Vec<CollisionVolume>,
}

impl CollisionBvh {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.volumes.clear();
    }

    pub fn insert(&mut self, entity: EntityId, aabb: Aabb, layer_mask: u32) {
        self.volumes.push(CollisionVolume {
            entity,
            aabb,
            layer_mask,
        });
    }

    /// Raycasts against volumes matching `mask`, returning nearest hit within `max_dist`.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32, mask: u32) -> Option<RayHit> {
        let ndir = safe_normalize(&dir);
        let mut best: Option<RayHit> = None;
        for vol in &self.volumes {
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
        best
    }

    pub fn sphere_overlap(&self, center: Vec3, radius: f32, mask: u32) -> Vec<EntityId> {
        let r_sq = radius * radius;
        let mut hits: Vec<EntityId> = self
            .volumes
            .iter()
            .filter(|v| {
                if v.layer_mask & mask == 0 {
                    return false;
                }
                let cx = center.x.clamp(v.aabb.min.x, v.aabb.max.x);
                let cy = center.y.clamp(v.aabb.min.y, v.aabb.max.y);
                let cz = center.z.clamp(v.aabb.min.z, v.aabb.max.z);
                let dx = center.x - cx;
                let dy = center.y - cy;
                let dz = center.z - cz;
                dx * dx + dy * dy + dz * dz <= r_sq
            })
            .map(|v| v.entity)
            .collect();
        hits.sort();
        hits.dedup();
        hits
    }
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

/// Large-world integer chunk index (`ADR-008`).
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
pub struct ChunkCoord {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

/// Local chunk-relative offset in meters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LocalOffset {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl ChunkCoord {
    pub const CHUNK_SIZE_M: f64 = 128.0;

    /// Computes camera-relative `f32` position in `f64` precision (zero jitter at 100km+).
    pub fn camera_relative_f32(
        entity_chunk: ChunkCoord,
        entity_local: LocalOffset,
        cam_chunk: ChunkCoord,
        cam_local: LocalOffset,
    ) -> Vec3 {
        let dx = f64::from(entity_chunk.x - cam_chunk.x) * Self::CHUNK_SIZE_M
            + (f64::from(entity_local.x) - f64::from(cam_local.x));
        let dy = f64::from(entity_chunk.y - cam_chunk.y) * Self::CHUNK_SIZE_M
            + (f64::from(entity_local.y) - f64::from(cam_local.y));
        let dz = f64::from(entity_chunk.z - cam_chunk.z) * Self::CHUNK_SIZE_M
            + (f64::from(entity_local.z) - f64::from(cam_local.z));
        Vec3::new(dx as f32, dy as f32, dz as f32)
    }
}

/// Predictive world cell streamer with Physics Floor Safety Lock (`ADR-010`).
#[derive(Clone, Debug)]
pub struct WorldCellStreamer {
    pub cell_size_m: f32,
    pub analytical_fallback_y: f32,
    loaded_cells: BTreeSet<(i32, i32)>,
    heightfield: HeightField,
    pub safety_lock_triggers: u64,
}

impl WorldCellStreamer {
    pub fn new(cell_size_m: f32, heightfield: HeightField, analytical_fallback_y: f32) -> Self {
        Self {
            cell_size_m: cell_size_m.max(8.0),
            analytical_fallback_y,
            loaded_cells: BTreeSet::new(),
            heightfield,
            safety_lock_triggers: 0,
        }
    }

    pub fn cell_of(&self, x: f32, z: f32) -> (i32, i32) {
        (
            (x / self.cell_size_m).floor() as i32,
            (z / self.cell_size_m).floor() as i32,
        )
    }

    /// Streams cells inside the radius + velocity prediction cone; returns newly loaded cell count.
    pub fn update_predictive(&mut self, pos: Vec3, velocity: Vec3, radius_cells: i32) -> usize {
        let mut added = 0usize;
        let predicted = pos + velocity * 1.5;
        for anchor in [pos, predicted] {
            let (cx, cz) = self.cell_of(anchor.x, anchor.z);
            for dz in -radius_cells..=radius_cells {
                for dx in -radius_cells..=radius_cells {
                    if self.loaded_cells.insert((cx + dx, cz + dz)) {
                        added += 1;
                    }
                }
            }
        }
        added
    }

    pub fn unload_all(&mut self) {
        self.loaded_cells.clear();
    }

    /// Physics Floor Safety Lock: if the target cell is unloaded during teleport/high-speed flight,
    /// clamps safely to `analytical_fallback_y` instead of dropping the player into the void.
    pub fn sample_height_safe(&mut self, x: f32, z: f32) -> (f32, bool) {
        let cell = self.cell_of(x, z);
        if !self.loaded_cells.contains(&cell) {
            self.safety_lock_triggers += 1;
            return (self.analytical_fallback_y, true);
        }
        match self.heightfield.sample_height(x, z) {
            Some(y) => (y, false),
            None => {
                self.safety_lock_triggers += 1;
                (self.analytical_fallback_y, true)
            }
        }
    }

    pub fn loaded_cell_count(&self) -> usize {
        self.loaded_cells.len()
    }
}
