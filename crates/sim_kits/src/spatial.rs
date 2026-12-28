//! CPU-first spatial authority (`ADR-008`, `ADR-010`):
//! - LOD0 bilinear `HeightField` with cave `Hole Mask`
//! - Layered `CollisionBvh` (`LAYER_DEFAULT`, `LAYER_CAMERA_COLLISION`, `LAYER_HITBOX`, `LAYER_RAGDOLL`)
//! - `ChunkCoord` + `LocalOffset` large-world coordinates (`f64` camera-relative)
//! - `WorldCellStreamer` with predictive cone prefetch & Physics Floor Safety Lock

pub use crate::spatial_bvh::{
    CollisionBvh, CollisionVolume, LAYER_ALL, LAYER_CAMERA_COLLISION, LAYER_DEFAULT, LAYER_HITBOX,
    LAYER_RAGDOLL, RayHit,
};
use core_math::{Vec3, safe_normalize};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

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
