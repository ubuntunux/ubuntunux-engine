use crate::components::{ActorMeta, LinearVelocity, PrevTransform, RenderMeshBinding};
use core_math::Transform;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::fmt;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ComponentRegistryError {
    #[error("unregistered component '{0}'")]
    UnknownComponent(String),
    #[error("failed to patch component '{component}': {reason}")]
    PatchFailed { component: String, reason: String },
}

#[derive(Clone, Copy)]
struct ComponentOps {
    clone_into: fn(&hecs::World, hecs::Entity, &mut hecs::World, hecs::Entity),
    to_json: fn(&hecs::World, hecs::Entity) -> Option<serde_json::Value>,
    patch_json: fn(&mut hecs::World, hecs::Entity, &serde_json::Value) -> Result<(), String>,
    hash_into: fn(&hecs::World, hecs::Entity, &mut blake3::Hasher),
}

/// Ordered component registry enabling deterministic cloning, JSON inspection,
/// partial JSON patching, and canonical BLAKE3 state hashing over `hecs::World`.
#[derive(Clone, Default)]
pub struct ComponentRegistry {
    ops: BTreeMap<String, ComponentOps>,
}

impl fmt::Debug for ComponentRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComponentRegistry")
            .field("components", &self.ops.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl ComponentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_core_components() -> Self {
        let mut reg = Self::new();
        reg.register::<Transform>("transform");
        reg.register::<PrevTransform>("prev_transform");
        reg.register::<ActorMeta>("actor_meta");
        reg.register::<LinearVelocity>("linear_velocity");
        reg.register::<RenderMeshBinding>("render_mesh");
        reg
    }

    pub fn register<C>(&mut self, name: &str)
    where
        C: hecs::Component + Clone + Serialize + DeserializeOwned,
    {
        self.ops.insert(
            name.to_owned(),
            ComponentOps {
                clone_into: clone_component::<C>,
                to_json: component_to_json::<C>,
                patch_json: patch_component_json::<C>,
                hash_into: hash_component::<C>,
            },
        );
    }

    pub fn is_registered(&self, name: &str) -> bool {
        self.ops.contains_key(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.ops.keys().map(String::as_str)
    }

    pub fn clone_entity_components(
        &self,
        src_world: &hecs::World,
        src_entity: hecs::Entity,
        dst_world: &mut hecs::World,
        dst_entity: hecs::Entity,
    ) {
        for ops in self.ops.values() {
            (ops.clone_into)(src_world, src_entity, dst_world, dst_entity);
        }
    }

    pub fn inspect_entity(
        &self,
        world: &hecs::World,
        entity: hecs::Entity,
    ) -> BTreeMap<String, serde_json::Value> {
        let mut out = BTreeMap::new();
        for (name, ops) in &self.ops {
            if let Some(value) = (ops.to_json)(world, entity) {
                out.insert(name.clone(), value);
            }
        }
        out
    }

    pub fn patch_entity(
        &self,
        world: &mut hecs::World,
        entity: hecs::Entity,
        component: &str,
        patch: &serde_json::Value,
    ) -> Result<(), ComponentRegistryError> {
        let ops = self
            .ops
            .get(component)
            .ok_or_else(|| ComponentRegistryError::UnknownComponent(component.to_owned()))?;
        (ops.patch_json)(world, entity, patch).map_err(|reason| {
            ComponentRegistryError::PatchFailed {
                component: component.to_owned(),
                reason,
            }
        })
    }

    pub fn hash_entity_components(
        &self,
        world: &hecs::World,
        entity: hecs::Entity,
        hasher: &mut blake3::Hasher,
    ) {
        for (name, ops) in &self.ops {
            hasher.update(name.as_bytes());
            hasher.update(&[0]);
            (ops.hash_into)(world, entity, hasher);
            hasher.update(&[0xFF]);
        }
    }
}

fn clone_component<C: hecs::Component + Clone>(
    src_world: &hecs::World,
    src_entity: hecs::Entity,
    dst_world: &mut hecs::World,
    dst_entity: hecs::Entity,
) {
    if let Ok(comp) = src_world.get::<&C>(src_entity) {
        let value = (*comp).clone();
        let _ = dst_world.insert_one(dst_entity, value);
    }
}

fn component_to_json<C: hecs::Component + Serialize>(
    world: &hecs::World,
    entity: hecs::Entity,
) -> Option<serde_json::Value> {
    let comp = world.get::<&C>(entity).ok()?;
    serde_json::to_value(&*comp).ok()
}

fn patch_component_json<C: hecs::Component + Serialize + DeserializeOwned>(
    world: &mut hecs::World,
    entity: hecs::Entity,
    patch: &serde_json::Value,
) -> Result<(), String> {
    let existing = world
        .get::<&C>(entity)
        .ok()
        .and_then(|c| serde_json::to_value(&*c).ok());

    let merged = match (existing, patch) {
        (Some(mut base), serde_json::Value::Object(patch_map)) if base.is_object() => {
            if let Some(base_map) = base.as_object_mut() {
                for (k, v) in patch_map {
                    base_map.insert(k.clone(), v.clone());
                }
            }
            base
        }
        _ => patch.clone(),
    };

    let decoded: C = serde_json::from_value(merged).map_err(|e| e.to_string())?;
    world.insert_one(entity, decoded).map_err(|e| e.to_string())
}

fn hash_component<C: hecs::Component + Serialize>(
    world: &hecs::World,
    entity: hecs::Entity,
    hasher: &mut blake3::Hasher,
) {
    let Ok(comp) = world.get::<&C>(entity) else {
        hasher.update(&[0]);
        return;
    };
    hasher.update(&[1]);
    let mut value = serde_json::to_value(&*comp).expect("registered component must serialize");
    normalize_json_negative_zero(&mut value);
    let bytes = serde_json::to_vec(&value).expect("canonical JSON value must serialize");
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(&bytes);
}

/// Normalizes `-0.0` floats to `+0.0` in JSON values so IEEE-754 signed zero
/// never produces spurious `BLAKE3` state hash differences.
pub(crate) fn normalize_json_negative_zero(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Number(num) => {
            if let Some(f) = num.as_f64()
                && f == 0.0
                && f.is_sign_negative()
                && let Some(pos_zero) = serde_json::Number::from_f64(0.0)
            {
                *num = pos_zero;
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                normalize_json_negative_zero(item);
            }
        }
        serde_json::Value::Object(map) => {
            for v in map.values_mut() {
                normalize_json_negative_zero(v);
            }
        }
        _ => {}
    }
}
