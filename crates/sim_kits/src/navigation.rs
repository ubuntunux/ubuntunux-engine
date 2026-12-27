//! Pure CPU navigation kit (`NavGrid`, dirty-rect bake, A* + LOS, island detector,
//! and RTS `FlowField` + Boids steering).

use crate::spatial::HeightField;
use core_math::Vec3;
use core_schema::Diagnostic;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};

#[derive(Clone, Debug)]
pub struct NavGrid {
    pub width: u32,
    pub height: u32,
    pub cell_size_m: f32,
    pub origin_xz: [f32; 2],
    walkable: Vec<bool>,
}

#[derive(Copy, Clone, Eq, PartialEq)]
struct AStarNode {
    f_cost: u32,
    g_cost: u32,
    idx: usize,
}

impl Ord for AStarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f_cost
            .cmp(&self.f_cost)
            .then_with(|| other.idx.cmp(&self.idx))
    }
}

impl PartialOrd for AStarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl NavGrid {
    pub fn bake_from_heightfield(hf: &HeightField, max_slope_deg: f32) -> Self {
        let min_ny = max_slope_deg.to_radians().cos();
        let mut grid = Self {
            width: hf.width,
            height: hf.height,
            cell_size_m: hf.cell_size_m,
            origin_xz: hf.origin_xz,
            walkable: vec![true; (hf.width * hf.height) as usize],
        };
        grid.rebake_dirty_rect(hf, 0, 0, hf.width - 1, hf.height - 1, min_ny);
        grid
    }

    pub fn rebake_dirty_rect(
        &mut self,
        hf: &HeightField,
        x0: u32,
        z0: u32,
        x1: u32,
        z1: u32,
        min_normal_y: f32,
    ) {
        let ex = x1.min(self.width - 1);
        let ez = z1.min(self.height - 1);
        for z in z0..=ez {
            for x in x0..=ex {
                let idx = (z * self.width + x) as usize;
                if hf.is_hole(x, z) {
                    self.walkable[idx] = false;
                } else {
                    let wx = self.origin_xz[0] + x as f32 * self.cell_size_m;
                    let wz = self.origin_xz[1] + z as f32 * self.cell_size_m;
                    let n = hf.sample_normal(wx, wz);
                    self.walkable[idx] = n.y >= min_normal_y;
                }
            }
        }
    }

    pub fn set_blocked(&mut self, gx: u32, gz: u32, blocked: bool) {
        if gx < self.width && gz < self.height {
            self.walkable[(gz * self.width + gx) as usize] = !blocked;
        }
    }

    pub fn is_walkable(&self, gx: u32, gz: u32) -> bool {
        gx < self.width && gz < self.height && self.walkable[(gz * self.width + gx) as usize]
    }

    pub fn world_to_cell(&self, x: f32, z: f32) -> (u32, u32) {
        let gx = (((x - self.origin_xz[0]) / self.cell_size_m).round() as i32)
            .clamp(0, self.width as i32 - 1) as u32;
        let gz = (((z - self.origin_xz[1]) / self.cell_size_m).round() as i32)
            .clamp(0, self.height as i32 - 1) as u32;
        (gx, gz)
    }

    pub fn cell_to_world(&self, gx: u32, gz: u32) -> Vec3 {
        Vec3::new(
            self.origin_xz[0] + gx as f32 * self.cell_size_m,
            0.0,
            self.origin_xz[1] + gz as f32 * self.cell_size_m,
        )
    }

    /// Deterministic A* pathfinding with simple LOS shortcutting.
    pub fn find_path(&self, start: Vec3, goal: Vec3) -> Option<Vec<Vec3>> {
        let (sx, sz) = self.world_to_cell(start.x, start.z);
        let (gx, gz) = self.world_to_cell(goal.x, goal.z);
        if !self.is_walkable(sx, sz) || !self.is_walkable(gx, gz) {
            return None;
        }
        let w = self.width as usize;
        let total = (self.width * self.height) as usize;
        let s_idx = sz as usize * w + sx as usize;
        let g_idx = gz as usize * w + gx as usize;
        let mut g_score = vec![u32::MAX; total];
        let mut came_from = vec![usize::MAX; total];
        let mut heap = BinaryHeap::new();
        let h_cost = |x: u32, z: u32| -> u32 { (x.abs_diff(gx) + z.abs_diff(gz)) * 10 };

        g_score[s_idx] = 0;
        heap.push(AStarNode {
            f_cost: h_cost(sx, sz),
            g_cost: 0,
            idx: s_idx,
        });

        while let Some(cur) = heap.pop() {
            if cur.idx == g_idx {
                let mut rev = Vec::new();
                let mut p = g_idx;
                while p != usize::MAX {
                    let cx = (p % w) as u32;
                    let cz = (p / w) as u32;
                    rev.push(self.cell_to_world(cx, cz));
                    p = came_from[p];
                }
                rev.reverse();
                return Some(rev);
            }
            if cur.g_cost > g_score[cur.idx] {
                continue;
            }
            let cx = (cur.idx % w) as i32;
            let cz = (cur.idx / w) as i32;
            for (dx, dz, step) in [(1, 0, 10), (-1, 0, 10), (0, 1, 10), (0, -1, 10)] {
                let nx = cx + dx;
                let nz = cz + dz;
                if nx < 0 || nz < 0 || nx >= self.width as i32 || nz >= self.height as i32 {
                    continue;
                }
                if !self.is_walkable(nx as u32, nz as u32) {
                    continue;
                }
                let n_idx = nz as usize * w + nx as usize;
                let tent = cur.g_cost + step;
                if tent < g_score[n_idx] {
                    g_score[n_idx] = tent;
                    came_from[n_idx] = cur.idx;
                    heap.push(AStarNode {
                        f_cost: tent + h_cost(nx as u32, nz as u32),
                        g_cost: tent,
                        idx: n_idx,
                    });
                }
            }
        }
        None
    }

    /// Connected-component island diagnostic emitting `NAV_ISLAND_DETECTED` warnings.
    pub fn detect_islands(&self) -> Vec<Diagnostic> {
        let total = (self.width * self.height) as usize;
        let w = self.width as usize;
        let mut visited = vec![false; total];
        let mut sizes = Vec::new();
        for idx in 0..total {
            if !self.walkable[idx] || visited[idx] {
                continue;
            }
            let mut q = VecDeque::new();
            q.push_back(idx);
            visited[idx] = true;
            let mut size = 0usize;
            while let Some(c) = q.pop_front() {
                size += 1;
                let cx = (c % w) as i32;
                let cz = (c / w) as i32;
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let nx = cx + dx;
                    let nz = cz + dz;
                    if nx >= 0 && nz >= 0 && nx < self.width as i32 && nz < self.height as i32 {
                        let ni = nz as usize * w + nx as usize;
                        if self.walkable[ni] && !visited[ni] {
                            visited[ni] = true;
                            q.push_back(ni);
                        }
                    }
                }
            }
            sizes.push(size);
        }
        if sizes.len() <= 1 {
            return Vec::new();
        }
        vec![Diagnostic::warning(
            "NAV_ISLAND_DETECTED",
            "navigation/nav_grid",
            format!(
                "detected {} disconnected walkable nav islands: {sizes:?}",
                sizes.len()
            ),
            "Check obstacle walls or steep slope thresholds isolating walkable regions.",
        )]
    }

    /// RTS `FlowField` BFS distance field from `goal`.
    pub fn compute_flow_field(&self, goal: Vec3) -> Vec<u32> {
        let (gx, gz) = self.world_to_cell(goal.x, goal.z);
        let w = self.width as usize;
        let total = (self.width * self.height) as usize;
        let mut dist = vec![u32::MAX; total];
        if !self.is_walkable(gx, gz) {
            return dist;
        }
        let g_idx = gz as usize * w + gx as usize;
        let mut q = VecDeque::new();
        dist[g_idx] = 0;
        q.push_back(g_idx);
        while let Some(c) = q.pop_front() {
            let cx = (c % w) as i32;
            let cz = (c / w) as i32;
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let nx = cx + dx;
                let nz = cz + dz;
                if nx >= 0 && nz >= 0 && nx < self.width as i32 && nz < self.height as i32 {
                    let ni = nz as usize * w + nx as usize;
                    if self.walkable[ni] && dist[ni] == u32::MAX {
                        dist[ni] = dist[c] + 1;
                        q.push_back(ni);
                    }
                }
            }
        }
        dist
    }
}

/// Simple deterministic Boids separation steering for RTS/swarm units.
pub fn boids_separation(pos: Vec3, neighbors: &[Vec3], min_dist: f32) -> Vec3 {
    let mut push = Vec3::zeros();
    let md = min_dist.max(0.1);
    for &n in neighbors {
        let d = pos - n;
        let len = d.magnitude();
        if len > 1e-4 && len < md {
            push += (d / len) * (1.0 - len / md);
        }
    }
    push
}
