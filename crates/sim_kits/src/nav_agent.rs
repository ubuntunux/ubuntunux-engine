//! High-level `NavAgent`: A* corner smoothing, `FlowField` blending, local `Boids` separation,
//! and deterministic stuck-detection tangent recovery (`Phase 9-A`).

use crate::navigation::NavGrid;
use core_math::{Vec3, safe_normalize};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NavAgentConfig {
    pub max_speed_mps: f32,
    pub arrive_radius_m: f32,
    pub avoid_radius_m: f32,
    pub stuck_dist_eps_m: f32,
    pub stuck_ticks_threshold: u32,
}

impl Default for NavAgentConfig {
    fn default() -> Self {
        Self {
            max_speed_mps: 4.5,
            arrive_radius_m: 0.45,
            avoid_radius_m: 1.1,
            stuck_dist_eps_m: 0.015,
            stuck_ticks_threshold: 18,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NavAgentState {
    pub position: Vec3,
    pub velocity: Vec3,
    pub waypoints: Vec<Vec3>,
    pub current_wp: usize,
    pub stuck_ticks: u32,
    pub recovery_count: u32,
    pub config: NavAgentConfig,
    last_pos: Vec3,
}

impl NavAgentState {
    pub fn new(position: Vec3, config: NavAgentConfig) -> Self {
        Self {
            position,
            velocity: Vec3::zeros(),
            waypoints: Vec::new(),
            current_wp: 0,
            stuck_ticks: 0,
            recovery_count: 0,
            config,
            last_pos: position,
        }
    }

    fn has_walkable_los(nav: &NavGrid, a: Vec3, b: Vec3) -> bool {
        let d = (b - a).magnitude();
        let steps = ((d / (nav.cell_size_m * 0.5).max(0.1)).ceil() as usize).max(1);
        for i in 1..steps {
            let t = i as f32 / steps as f32;
            let p = a + (b - a) * t;
            let (gx, gz) = nav.world_to_cell(p.x, p.z);
            if !nav.is_walkable(gx, gz) {
                return false;
            }
        }
        true
    }

    /// Computes A* path and prunes redundant intermediate corners via walkable LOS.
    pub fn set_destination(&mut self, nav: &NavGrid, goal: Vec3) -> bool {
        let Some(raw) = nav.find_path(self.position, goal) else {
            self.waypoints.clear();
            self.current_wp = 0;
            return false;
        };
        if raw.len() <= 2 {
            self.waypoints = raw;
            self.current_wp = 0;
            return true;
        }
        let mut smoothed = vec![raw[0]];
        let mut anchor = 0usize;
        while anchor + 1 < raw.len() {
            let mut farthest = anchor + 1;
            for cand in (anchor + 2)..raw.len() {
                if Self::has_walkable_los(nav, raw[anchor], raw[cand]) {
                    farthest = cand;
                }
            }
            smoothed.push(raw[farthest]);
            anchor = farthest;
        }
        self.waypoints = smoothed;
        self.current_wp = 0;
        true
    }

    /// Steers using waypoints (or optional `FlowField`), neighbor separation, and stuck recovery.
    pub fn step_steer(
        &mut self,
        neighbors: &[Vec3],
        flow_field: Option<&[u32]>,
        nav: &NavGrid,
        dt: f32,
    ) -> Vec3 {
        let mut desired = Vec3::zeros();
        if let Some(&wp) = self.waypoints.get(self.current_wp) {
            let to_wp = Vec3::new(wp.x - self.position.x, 0.0, wp.z - self.position.z);
            let dist = to_wp.magnitude();
            if dist <= self.config.arrive_radius_m && self.current_wp + 1 < self.waypoints.len() {
                self.current_wp += 1;
            } else if dist > self.config.arrive_radius_m {
                desired = safe_normalize(&to_wp) * self.config.max_speed_mps;
            }
        } else if let Some(ff) = flow_field {
            let (gx, gz) = nav.world_to_cell(self.position.x, self.position.z);
            let w = nav.width as usize;
            let mut best_cost = u32::MAX;
            let mut best_dir = Vec3::zeros();
            for dz in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dz == 0 {
                        continue;
                    }
                    let nx = gx as i32 + dx;
                    let nz = gz as i32 + dz;
                    if nx < 0 || nz < 0 || nx >= nav.width as i32 || nz >= nav.height as i32 {
                        continue;
                    }
                    let idx = nz as usize * w + nx as usize;
                    if let Some(&c) = ff.get(idx)
                        && c < best_cost
                    {
                        best_cost = c;
                        best_dir = safe_normalize(&Vec3::new(dx as f32, 0.0, dz as f32));
                    }
                }
            }
            desired = best_dir * self.config.max_speed_mps;
        }

        // Local Boids separation.
        let mut sep = Vec3::zeros();
        let r = self.config.avoid_radius_m.max(0.1);
        for &nb in neighbors {
            let d = Vec3::new(self.position.x - nb.x, 0.0, self.position.z - nb.z);
            let mag = d.magnitude();
            if mag > 1e-4 && mag < r {
                sep += (d / mag) * ((r - mag) / r) * self.config.max_speed_mps;
            }
        }

        let moved = (self.position - self.last_pos).magnitude();
        if desired.magnitude_squared() > 0.01 && moved < self.config.stuck_dist_eps_m {
            self.stuck_ticks += 1;
            if self.stuck_ticks >= self.config.stuck_ticks_threshold {
                self.recovery_count += 1;
                self.stuck_ticks = 0;
                // Tangent sidestep to break deadlocks deterministically.
                let tangent = Vec3::new(-desired.z, 0.0, desired.x);
                desired = safe_normalize(&tangent) * self.config.max_speed_mps;
            }
        } else {
            self.stuck_ticks = 0;
        }

        let mut steer = desired + sep * 0.65;
        let mag = steer.magnitude();
        if mag > self.config.max_speed_mps {
            steer *= self.config.max_speed_mps / mag;
        }
        self.last_pos = self.position;
        self.velocity = steer;
        self.position += steer * dt;
        steer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial::HeightField;

    #[test]
    fn nav_agent_smooths_path_avoids_neighbors_and_recovers_stuck() {
        let hf = HeightField::flat(17, 17, 1.0, 0.0);
        let nav = NavGrid::bake_from_heightfield(&hf, 45.0);
        let mut agent = NavAgentState::new(Vec3::new(-6.0, 0.0, -6.0), NavAgentConfig::default());
        assert!(agent.set_destination(&nav, Vec3::new(6.0, 0.0, 6.0)));
        assert!(
            agent.waypoints.len() <= 3,
            "LOS smoothing should prune corners"
        );
        let v = agent.step_steer(&[Vec3::new(-5.8, 0.0, -6.0)], None, &nav, 1.0 / 60.0);
        assert!(v.magnitude() > 0.1);

        // Force stuck condition without moving.
        let frozen = agent.position;
        for _ in 0..20 {
            agent.position = frozen;
            agent.last_pos = frozen;
            let _ = agent.step_steer(&[], None, &nav, 1.0 / 60.0);
        }
        assert!(agent.recovery_count >= 1);
    }
}
