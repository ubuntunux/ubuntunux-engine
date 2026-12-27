//! `Hybrid SimWorld` extensions (`ADR-008`, `ADR-009`):
//! - Deterministic `(Tick, PlayerId, InputFrame)` input buffer
//! - `RelationTable` for parent/socket/mount/target links
//! - Isolated `CosmeticWorld` (never contaminates `SimWorld::state_hash()`)
//! - `BehaviorRegistry` runtime strategy hot-swap
//! - Generation-cached `TuningParam<T>`
//! - `SmartObjectAffordance` tags
//! - `rayon` Read-Only Gather -> Sort -> Sequential Apply helper
//! - Serializable `TypedResources`

use core_ids::EntityId;
use core_math::Vec3;
use core_schema::TuningStore;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::marker::PhantomData;

/// Serializable per-tick player input frame shared across local, replay, and QUIC/rollback net boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InputFrame {
    pub tick: u64,
    pub player_id: u32,
    pub move_xz: [f32; 2],
    pub aim_yaw_rad: f32,
    pub buttons: u32,
}

impl InputFrame {
    pub const BTN_LIGHT_ATTACK: u32 = 1 << 0;
    pub const BTN_HEAVY_ATTACK: u32 = 1 << 1;
    pub const BTN_DODGE: u32 = 1 << 2;
    pub const BTN_GUARD: u32 = 1 << 3;
    pub const BTN_JUMP: u32 = 1 << 4;
    pub const BTN_INTERACT: u32 = 1 << 5;
}

/// Deterministic input buffer keyed by tick and ordered by `player_id`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InputBuffer {
    frames: BTreeMap<u64, Vec<InputFrame>>,
}

impl InputBuffer {
    pub fn push(&mut self, frame: InputFrame) {
        let bucket = self.frames.entry(frame.tick).or_default();
        bucket.retain(|f| f.player_id != frame.player_id);
        bucket.push(frame);
        bucket.sort_by_key(|f| f.player_id);
    }

    pub fn take_tick(&mut self, tick: u64) -> Vec<InputFrame> {
        self.frames.remove(&tick).unwrap_or_default()
    }

    pub fn get_tick(&self, tick: u64) -> &[InputFrame] {
        self.frames.get(&tick).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn len_ticks(&self) -> usize {
        self.frames.len()
    }
}

/// Semantic entity relationship edge stored outside ECS components (`ADR-008`).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    Parent,
    EquippedSocket,
    Mount,
    Target,
}

/// Deterministic entity relationship table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationTable {
    edges: BTreeMap<(EntityId, RelationKind), Vec<EntityId>>,
}

impl RelationTable {
    pub fn link(&mut self, src: EntityId, kind: RelationKind, dst: EntityId) {
        let list = self.edges.entry((src, kind)).or_default();
        if !list.contains(&dst) {
            list.push(dst);
            list.sort();
        }
    }

    pub fn unlink(&mut self, src: EntityId, kind: RelationKind, dst: EntityId) {
        if let Some(list) = self.edges.get_mut(&(src, kind)) {
            list.retain(|&e| e != dst);
            if list.is_empty() {
                self.edges.remove(&(src, kind));
            }
        }
    }

    pub fn targets(&self, src: EntityId, kind: RelationKind) -> &[EntityId] {
        self.edges
            .get(&(src, kind))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn remove_entity(&mut self, entity: EntityId) {
        self.edges.retain(|(src, _), dsts| {
            dsts.retain(|&d| d != entity);
            *src != entity && !dsts.is_empty()
        });
    }
}

/// Local visual-only effect entry isolated from deterministic simulation hashing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CosmeticEffect {
    pub kind: String,
    pub position: Vec3,
    pub ttl_ticks: u32,
}

/// Isolated cosmetic world for sparks, dust, decals, and footprints (`ADR-008`).
#[derive(Clone, Debug, Default)]
pub struct CosmeticWorld {
    effects: Vec<CosmeticEffect>,
}

impl CosmeticWorld {
    pub fn spawn(&mut self, kind: impl Into<String>, position: Vec3, ttl_ticks: u32) {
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
}

/// Runtime strategy hot-swap table mapping `(domain, actor_key) -> strategy_name` (`ADR-009`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BehaviorRegistry {
    bindings: BTreeMap<(String, String), String>,
}

impl BehaviorRegistry {
    pub fn set_strategy(
        &mut self,
        domain: impl Into<String>,
        actor_key: impl Into<String>,
        strategy: impl Into<String>,
    ) {
        self.bindings
            .insert((domain.into(), actor_key.into()), strategy.into());
    }

    pub fn strategy(&self, domain: &str, actor_key: &str) -> Option<&str> {
        self.bindings
            .get(&(domain.to_owned(), actor_key.to_owned()))
            .map(String::as_str)
    }
}

/// Generation-cached `O(1)` view over a [`TuningStore`] entry (`ADR-009`).
#[derive(Clone, Debug)]
pub struct TuningParam<T> {
    group: String,
    key: String,
    cached_generation: u64,
    cached_value: T,
    _marker: PhantomData<T>,
}

impl<T: Clone + DeserializeOwned> TuningParam<T> {
    pub fn new(group: impl Into<String>, key: impl Into<String>, default_value: T) -> Self {
        Self {
            group: group.into(),
            key: key.into(),
            cached_generation: u64::MAX,
            cached_value: default_value,
            _marker: PhantomData,
        }
    }

    pub fn get(&mut self, store: &TuningStore) -> &T {
        let g = store.generation();
        if self.cached_generation != g {
            if let Some(val) = store.get(&self.group, &self.key)
                && let Ok(parsed) = serde_json::from_value::<T>(val.clone())
            {
                self.cached_value = parsed;
            }
            self.cached_generation = g;
        }
        &self.cached_value
    }
}

/// Interaction affordance metadata for world props and Smart Objects (`ADR-008`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SmartObjectAffordance {
    pub tags: Vec<String>,
    pub radius_m: f32,
}

/// Deterministic `rayon` Read-Only Gather -> Sort by `K` -> Sequential Apply helper (`ADR-008`).
/// Prohibits mutating shared world state from worker threads.
pub fn parallel_gather_apply<S, D, K, KF, GF, AF>(
    snapshots: &[S],
    gather: GF,
    sort_key: KF,
    mut apply: AF,
) where
    S: Sync,
    D: Send,
    K: Ord,
    GF: Fn(&S) -> D + Sync + Send,
    KF: Fn(&D) -> K,
    AF: FnMut(D),
{
    let mut deltas: Vec<D> = snapshots.par_iter().map(gather).collect();
    deltas.sort_by_key(|d| sort_key(d));
    for delta in deltas {
        apply(delta);
    }
}

/// Deterministic serializable singleton resource map on `Hybrid SimWorld`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TypedResources {
    entries: BTreeMap<String, serde_json::Value>,
}

impl TypedResources {
    pub fn set<T: Serialize>(&mut self, key: impl Into<String>, value: &T) {
        if let Ok(v) = serde_json::to_value(value) {
            self.entries.insert(key.into(), v);
        }
    }

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let v = self.entries.get(key)?;
        serde_json::from_value(v.clone()).ok()
    }

    pub fn state_hash(&self) -> String {
        let bytes = serde_json::to_vec(&self.entries).unwrap_or_default();
        blake3::hash(&bytes).to_hex().to_string()
    }
}
