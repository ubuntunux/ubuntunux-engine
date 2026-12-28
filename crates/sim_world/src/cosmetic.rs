//! Isolated `.fx`-driven `CosmeticWorld` (`ADR-008`, `Phase 9-B`).
//! Strictly separated from `SimWorld::state_hash()` and `SimWorld::rng_mut()` so
//! toggling VFX emitters, particle bursts, or weapon ribbon trails never perturbs
//! deterministic gameplay simulation state.

use core_math::{SeededRng, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Local visual-only effect entry isolated from deterministic simulation hashing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CosmeticEffect {
    pub kind: String,
    pub position: Vec3,
    pub ttl_ticks: u32,
}

fn default_one_f32() -> f32 {
    1.0
}
fn default_true() -> bool {
    true
}
fn default_color_start() -> [f32; 4] {
    [1.0, 0.85, 0.35, 1.0]
}
fn default_color_end() -> [f32; 4] {
    [1.0, 0.25, 0.05, 0.0]
}
fn default_size_start() -> f32 {
    0.18
}
fn default_size_end() -> f32 {
    0.04
}

/// Data-driven `.fx` emitter parameters matching `blender_addon_v2/export_fx.py`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FxEmitterSpec {
    #[serde(default)]
    pub fx_id: String,
    #[serde(default, alias = "rate_per_sec")]
    pub spawn_rate: f32,
    #[serde(default)]
    pub burst_count: u32,
    #[serde(default = "default_one_f32")]
    pub lifetime_sec: f32,
    #[serde(default = "default_one_f32", alias = "initial_speed_mps")]
    pub initial_speed: f32,
    #[serde(default)]
    pub spread_rad: f32,
    #[serde(default = "default_one_f32")]
    pub gravity_scale: f32,
    #[serde(default = "default_size_start")]
    pub size_start_m: f32,
    #[serde(default = "default_size_end")]
    pub size_end_m: f32,
    #[serde(default = "default_color_start")]
    pub color_start_rgba: [f32; 4],
    #[serde(default = "default_color_end")]
    pub color_end_rgba: [f32; 4],
    #[serde(default, alias = "audio_bank_ref")]
    pub audio_bank_id: Option<String>,
    #[serde(default = "default_true")]
    pub additive: bool,
}

impl Default for FxEmitterSpec {
    fn default() -> Self {
        Self {
            fx_id: "default_spark".to_owned(),
            spawn_rate: 0.0,
            burst_count: 16,
            lifetime_sec: 0.65,
            initial_speed: 3.5,
            spread_rad: 0.9,
            gravity_scale: 0.6,
            size_start_m: 0.18,
            size_end_m: 0.04,
            color_start_rgba: default_color_start(),
            color_end_rgba: default_color_end(),
            audio_bank_id: None,
            additive: true,
        }
    }
}

/// Schema v2 `.fx` JSON container emitted by `blender_addon_v2/export_fx.py`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FxAssetFile {
    #[serde(default)]
    pub schema_version: u32,
    pub fx_id: String,
    #[serde(default)]
    pub emitter: FxEmitterSpec,
}

/// Parses a schema v2 `.fx` JSON file (tolerant of missing optional fields).
pub fn parse_fx_asset_json(bytes: &[u8]) -> Result<FxAssetFile, serde_json::Error> {
    let mut asset: FxAssetFile = serde_json::from_slice(bytes)?;
    if asset.emitter.fx_id.is_empty() {
        asset.emitter.fx_id = asset.fx_id.clone();
    }
    Ok(asset)
}

/// Single particle spawn request handed to the GPU compute particle simulation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CosmeticParticleSeed {
    pub position: Vec3,
    pub velocity: Vec3,
    pub lifetime_sec: f32,
    pub size_start: f32,
    pub size_end: f32,
    pub gravity_scale: f32,
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
}

/// Active continuous `.fx` emitter living strictly inside [`CosmeticWorld`].
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveFxEmitter {
    pub spec_id: String,
    pub position: Vec3,
    pub direction: Vec3,
    pub remaining_sec: f32,
    pub spawn_accumulator: f32,
}

/// Cross-section sample along a melee/projectile weapon ribbon trail.
#[derive(Clone, Debug, PartialEq)]
pub struct RibbonSample {
    pub base_world: Vec3,
    pub tip_world: Vec3,
    pub age_sec: f32,
    pub max_age_sec: f32,
    pub color_rgba: [f32; 4],
}

/// Ordered weapon ribbon trail buffer rendered in the forward translucent pass.
#[derive(Clone, Debug, PartialEq)]
pub struct WeaponRibbonTrail {
    pub trail_id: String,
    pub max_samples: usize,
    pub samples: Vec<RibbonSample>,
}

/// Isolated cosmetic world for sparks, dust, decals, `.fx` emitters, and weapon ribbon trails.
#[derive(Clone, Debug)]
pub struct CosmeticWorld {
    enabled: bool,
    rng: SeededRng,
    effects: Vec<CosmeticEffect>,
    specs: BTreeMap<String, FxEmitterSpec>,
    emitters: Vec<ActiveFxEmitter>,
    pending_spawns: Vec<CosmeticParticleSeed>,
    ribbons: BTreeMap<String, WeaponRibbonTrail>,
}

impl Default for CosmeticWorld {
    fn default() -> Self {
        Self::new(0xC05E_71C5)
    }
}

impl CosmeticWorld {
    pub fn new(seed: u64) -> Self {
        Self {
            enabled: true,
            rng: SeededRng::from_seed(seed),
            effects: Vec::new(),
            specs: BTreeMap::new(),
            emitters: Vec::new(),
            pending_spawns: Vec::new(),
            ribbons: BTreeMap::new(),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.emitters.clear();
            self.pending_spawns.clear();
            self.ribbons.clear();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn spawn(&mut self, kind: impl Into<String>, position: Vec3, ttl_ticks: u32) {
        if !self.enabled {
            return;
        }
        self.effects.push(CosmeticEffect {
            kind: kind.into(),
            position,
            ttl_ticks: ttl_ticks.max(1),
        });
    }

    pub fn tick(&mut self) {
        self.effects.retain_mut(|ef| {
            ef.ttl_ticks = ef.ttl_ticks.saturating_sub(1);
            ef.ttl_ticks > 0
        });
    }

    pub fn effects(&self) -> &[CosmeticEffect] {
        &self.effects
    }

    pub fn register_fx_spec(&mut self, mut spec: FxEmitterSpec) {
        if spec.fx_id.is_empty() {
            spec.fx_id = "unnamed_fx".to_owned();
        }
        self.specs.insert(spec.fx_id.clone(), spec);
    }

    pub fn register_fx_asset(&mut self, asset: FxAssetFile) {
        let mut spec = asset.emitter;
        spec.fx_id = asset.fx_id;
        self.register_fx_spec(spec);
    }

    pub fn fx_spec(&self, fx_id: &str) -> Option<&FxEmitterSpec> {
        self.specs.get(fx_id)
    }

    pub fn spawn_emitter(
        &mut self,
        fx_id: &str,
        position: Vec3,
        direction: Vec3,
        duration_sec: f32,
    ) -> bool {
        if !self.enabled || !self.specs.contains_key(fx_id) {
            return false;
        }
        let dir = if direction.magnitude() > 1e-4 {
            direction.normalize()
        } else {
            Vec3::y()
        };
        self.emitters.push(ActiveFxEmitter {
            spec_id: fx_id.to_owned(),
            position,
            direction: dir,
            remaining_sec: duration_sec.max(0.01),
            spawn_accumulator: 0.0,
        });
        true
    }

    pub fn spawn_burst(&mut self, fx_id: &str, position: Vec3, direction: Vec3) -> usize {
        if !self.enabled {
            return 0;
        }
        let Some(spec) = self.specs.get(fx_id).cloned() else {
            return 0;
        };
        let count = spec.burst_count as usize;
        let dir = if direction.magnitude() > 1e-4 {
            direction.normalize()
        } else {
            Vec3::y()
        };
        for _ in 0..count {
            let seed = self.make_particle_seed(&spec, position, dir);
            self.pending_spawns.push(seed);
        }
        count
    }

    fn make_particle_seed(
        &mut self,
        spec: &FxEmitterSpec,
        origin: Vec3,
        dir: Vec3,
    ) -> CosmeticParticleSeed {
        let az = self.rng.range_f32(0.0, std::f32::consts::TAU);
        let cone = self.rng.range_f32(0.0, spec.spread_rad.max(0.01));
        let (sa, ca) = az.sin_cos();
        let (sc, cc) = cone.sin_cos();
        let local = Vec3::new(sc * ca, cc, sc * sa);
        // Build orthonormal basis around `dir`.
        let up_ref = if dir.y.abs() > 0.9 {
            Vec3::x()
        } else {
            Vec3::y()
        };
        let tangent = dir.cross(&up_ref).normalize();
        let bitangent = dir.cross(&tangent).normalize();
        let vel_dir = (tangent * local.x + dir * local.y + bitangent * local.z).normalize();
        let speed = spec.initial_speed * self.rng.range_f32(0.55, 1.35);
        let life = (spec.lifetime_sec * self.rng.range_f32(0.7, 1.25)).max(0.05);
        CosmeticParticleSeed {
            position: origin,
            velocity: vel_dir * speed,
            lifetime_sec: life,
            size_start: spec.size_start_m,
            size_end: spec.size_end_m,
            gravity_scale: spec.gravity_scale,
            color_start: spec.color_start_rgba,
            color_end: spec.color_end_rgba,
        }
    }

    pub fn push_ribbon_sample(
        &mut self,
        trail_id: impl Into<String>,
        base_world: Vec3,
        tip_world: Vec3,
        max_age_sec: f32,
        color_rgba: [f32; 4],
    ) {
        if !self.enabled {
            return;
        }
        let id = trail_id.into();
        let entry = self
            .ribbons
            .entry(id.clone())
            .or_insert_with(|| WeaponRibbonTrail {
                trail_id: id,
                max_samples: 32,
                samples: Vec::new(),
            });
        entry.samples.push(RibbonSample {
            base_world,
            tip_world,
            age_sec: 0.0,
            max_age_sec: max_age_sec.max(0.05),
            color_rgba,
        });
        if entry.samples.len() > entry.max_samples {
            let excess = entry.samples.len() - entry.max_samples;
            entry.samples.drain(0..excess);
        }
    }

    pub fn step_cosmetics(&mut self, dt_sec: f32) {
        let dt = dt_sec.max(0.0);
        self.tick();
        if !self.enabled {
            return;
        }
        let mut active = std::mem::take(&mut self.emitters);
        let mut kept = Vec::with_capacity(active.len());
        for mut em in active.drain(..) {
            em.remaining_sec -= dt;
            if let Some(spec) = self.specs.get(&em.spec_id).cloned()
                && spec.spawn_rate > 0.0
            {
                em.spawn_accumulator += spec.spawn_rate * dt;
                while em.spawn_accumulator >= 1.0 {
                    em.spawn_accumulator -= 1.0;
                    let seed = self.make_particle_seed(&spec, em.position, em.direction);
                    self.pending_spawns.push(seed);
                }
            }
            if em.remaining_sec > 0.0 {
                kept.push(em);
            }
        }
        self.emitters = kept;

        self.ribbons.retain(|_, trail| {
            trail.samples.retain_mut(|s| {
                s.age_sec += dt;
                s.age_sec < s.max_age_sec
            });
            !trail.samples.is_empty()
        });
    }

    pub fn drain_particle_spawns(&mut self) -> Vec<CosmeticParticleSeed> {
        std::mem::take(&mut self.pending_spawns)
    }

    pub fn ribbon_trails(&self) -> &BTreeMap<String, WeaponRibbonTrail> {
        &self.ribbons
    }

    pub fn active_emitter_count(&self) -> usize {
        self.emitters.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SimConfig, SimWorld};
    use core_math::Transform;

    #[test]
    fn fx_json_burst_ribbon_and_simworld_isolation() {
        let json = br#"{
            "schema_version": 2,
            "fx_id": "hammer_spark_burst",
            "emitter": {
                "spawn_rate": 60.0,
                "burst_count": 24,
                "lifetime_sec": 0.5,
                "initial_speed": 4.2,
                "spread_rad": 1.1,
                "audio_bank_id": "hammer_impact"
            }
        }"#;
        let asset = parse_fx_asset_json(json).expect("valid .fx json");
        assert_eq!(asset.fx_id, "hammer_spark_burst");
        assert_eq!(asset.emitter.burst_count, 24);

        let mut sim_on = SimWorld::new(SimConfig {
            seed: 42,
            fixed_dt_sec: 1.0 / 60.0,
        });
        let mut sim_off = sim_on.clone();
        sim_on.spawn_actor("hero", None, Transform::IDENTITY);
        sim_off.spawn_actor("hero", None, Transform::IDENTITY);

        let mut cos_on = CosmeticWorld::new(77);
        cos_on.register_fx_asset(asset.clone());
        let mut cos_off = CosmeticWorld::new(77);
        cos_off.register_fx_asset(asset);
        cos_off.set_enabled(false);

        assert_eq!(
            cos_on.spawn_burst("hammer_spark_burst", Vec3::y(), Vec3::y()),
            24
        );
        assert_eq!(
            cos_off.spawn_burst("hammer_spark_burst", Vec3::y(), Vec3::y()),
            0
        );
        cos_on.spawn_emitter("hammer_spark_burst", Vec3::y(), Vec3::y(), 0.5);
        cos_on.push_ribbon_sample(
            "weapon",
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.5, 1.0, 0.0),
            0.25,
            [1.0, 0.85, 0.2, 1.0],
        );
        for _ in 0..10 {
            sim_on.step();
            sim_off.step();
            cos_on.step_cosmetics(1.0 / 60.0);
            cos_off.step_cosmetics(1.0 / 60.0);
        }
        assert!(!cos_on.drain_particle_spawns().is_empty());
        assert!(cos_off.drain_particle_spawns().is_empty());
        assert_eq!(cos_on.ribbon_trails().len(), 1);
        assert!(cos_off.ribbon_trails().is_empty());
        assert_eq!(sim_on.state_hash(), sim_off.state_hash());
    }
}
