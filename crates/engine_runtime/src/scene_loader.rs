//! Runtime `.scene` / `.hfield` / `.model` / `.matinst` loader via `VirtualAssetIo` (`Phase 7-F`).
//!
//! Strictly `unsafe_code = "forbid"`, zero direct `std::fs` calls, supports `HotReloadBridge` reload.

use crate::bridge::HotReloadBridge;
use core_ids::{AssetGuid, EntityId};
use core_math::{Aabb, Transform, Vec3};
use core_schema::VirtualAssetIo;
use serde::{Deserialize, Serialize};
use sim_world::{RenderMeshBinding, SimWorld};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneFileDto {
    #[serde(default)]
    pub schema_version: u32,
    pub scene_id: String,
    #[serde(default)]
    pub dummy_placeholder: bool,
    #[serde(default)]
    pub hfield_path: Option<String>,
    #[serde(default)]
    pub actors: Vec<SceneActorDto>,
    #[serde(default)]
    pub lights: Vec<SceneLightDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneActorDto {
    pub id: String,
    pub mesh_path: String,
    pub material_path: String,
    #[serde(default)]
    pub transform: [f32; 3],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneLightDto {
    pub name: String,
    pub kind: String,
    #[serde(default = "default_white")]
    pub color_rgb: [f32; 3],
    #[serde(default = "default_one")]
    pub intensity: f32,
    #[serde(default)]
    pub direction: Option<[f32; 3]>,
}

fn default_white() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_one() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelFileDto {
    #[serde(default)]
    pub schema_version: u32,
    pub name: String,
    pub mesh_path: String,
    #[serde(default)]
    pub game_data_archetype_id: Option<String>,
    #[serde(default)]
    pub colliders: Vec<ModelColliderDto>,
    #[serde(default)]
    pub sockets: Vec<ModelSocketDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelColliderDto {
    pub shape: String,
    #[serde(default)]
    pub radius: f32,
    #[serde(default)]
    pub height: f32,
    #[serde(default)]
    pub layer: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelSocketDto {
    pub name: String,
    pub bone: String,
    #[serde(default)]
    pub offset: [f32; 3],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MatInstDto {
    #[serde(default)]
    pub material_name: String,
    #[serde(default)]
    pub shader: Option<String>,
    #[serde(default)]
    pub material_parameters: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HeightFieldDto {
    pub width: u32,
    pub height: u32,
    pub cell_size_m: f32,
    #[serde(default)]
    pub origin_xz: [f32; 2],
    #[serde(default)]
    pub heights: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct LoadedSceneActor {
    pub id: String,
    pub entity: EntityId,
    pub mesh_path: String,
    pub material_path: String,
    pub albedo_texture_path: Option<String>,
    pub transform: Transform,
    pub colliders: Vec<ModelColliderDto>,
    pub sockets: Vec<ModelSocketDto>,
}

#[derive(Clone, Debug)]
pub struct LoadedSceneRuntime {
    pub scene_path: String,
    pub scene_id: String,
    pub hfield: Option<HeightFieldDto>,
    pub actors: Vec<LoadedSceneActor>,
    pub lights: Vec<SceneLightDto>,
    pub tracked_paths: Vec<String>,
    pub reload_generation: u64,
}

/// Data-driven `.scene` / `.hfield` / `.model` / `.matinst` loader consuming `VirtualAssetIo`.
pub struct SceneRuntimeLoader;

impl SceneRuntimeLoader {
    pub fn load_from_vfs(
        vfs: &dyn VirtualAssetIo,
        scene_path: &str,
        sim_world: &mut SimWorld,
    ) -> Result<LoadedSceneRuntime, String> {
        let raw_scene = vfs
            .read_bytes(scene_path)
            .map_err(|e| format!("failed to read scene '{scene_path}': {e}"))?;
        let dto: SceneFileDto = serde_json::from_slice(&raw_scene)
            .map_err(|e| format!("invalid scene JSON '{scene_path}': {e}"))?;

        let mut tracked_paths = vec![scene_path.to_owned()];
        let hfield = if let Some(ref hf_path) = dto.hfield_path {
            if vfs.exists(hf_path) {
                let raw_hf = vfs
                    .read_bytes(hf_path)
                    .map_err(|e| format!("failed to read hfield '{hf_path}': {e}"))?;
                let hf: HeightFieldDto = serde_json::from_slice(&raw_hf)
                    .map_err(|e| format!("invalid hfield JSON '{hf_path}': {e}"))?;
                tracked_paths.push(hf_path.clone());
                Some(hf)
            } else {
                None
            }
        } else {
            None
        };

        let mut actors = Vec::with_capacity(dto.actors.len());
        for a in &dto.actors {
            let mut albedo_texture_path = None;
            if vfs.exists(&a.material_path) {
                let raw_mat = vfs
                    .read_bytes(&a.material_path)
                    .map_err(|e| format!("failed to read matinst '{}': {e}", a.material_path))?;
                let mat: MatInstDto = serde_json::from_slice(&raw_mat)
                    .map_err(|e| format!("invalid matinst JSON '{}': {e}", a.material_path))?;
                tracked_paths.push(a.material_path.clone());
                albedo_texture_path = mat
                    .material_parameters
                    .get("textureBase")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }

            let model_path = format!("assets/models/{}.model", a.id);
            let (colliders, sockets) = if vfs.exists(&model_path) {
                let raw_mod = vfs
                    .read_bytes(&model_path)
                    .map_err(|e| format!("failed to read model '{model_path}': {e}"))?;
                let m: ModelFileDto = serde_json::from_slice(&raw_mod)
                    .map_err(|e| format!("invalid model JSON '{model_path}': {e}"))?;
                tracked_paths.push(model_path);
                (m.colliders, m.sockets)
            } else {
                (Vec::new(), Vec::new())
            };

            let mesh_guid = AssetGuid::from_logical_path(&a.mesh_path);
            let mat_guid = AssetGuid::from_logical_path(&a.material_path);
            let tf =
                Transform::from_position(Vec3::new(a.transform[0], a.transform[1], a.transform[2]));
            let entity = sim_world.spawn_actor(a.id.clone(), Some(mesh_guid), tf);
            sim_world.insert_component(
                entity,
                RenderMeshBinding {
                    mesh: mesh_guid,
                    material: mat_guid,
                    local_aabb: Aabb::new(Vec3::new(-0.7, 0.0, -0.7), Vec3::new(0.7, 1.9, 0.7)),
                    transparent: false,
                },
            );
            tracked_paths.push(a.mesh_path.clone());
            actors.push(LoadedSceneActor {
                id: a.id.clone(),
                entity,
                mesh_path: a.mesh_path.clone(),
                material_path: a.material_path.clone(),
                albedo_texture_path,
                transform: tf,
                colliders,
                sockets,
            });
        }

        tracked_paths.sort();
        tracked_paths.dedup();
        Ok(LoadedSceneRuntime {
            scene_path: scene_path.to_owned(),
            scene_id: dto.scene_id,
            hfield,
            actors,
            lights: dto.lights,
            tracked_paths,
            reload_generation: 0,
        })
    }

    /// Checks `HotReloadBridge` events against `scene.tracked_paths` and reloads if dirty.
    pub fn reload_if_dirty(
        vfs: &dyn VirtualAssetIo,
        bridge: &mut HotReloadBridge,
        scene: &mut LoadedSceneRuntime,
        sim_world: &mut SimWorld,
    ) -> Result<bool, String> {
        let events = bridge.drain_events();
        let dirty = events.iter().any(|ev| {
            scene
                .tracked_paths
                .iter()
                .any(|p| p == &ev.logical_path || p.ends_with(&ev.logical_path))
        });
        if !dirty {
            return Ok(false);
        }
        for actor in &scene.actors {
            let _ = sim_world.despawn(actor.entity);
        }
        let next_gen = scene.reload_generation + 1;
        let mut reloaded = Self::load_from_vfs(vfs, &scene.scene_path, sim_world)?;
        reloaded.reload_generation = next_gen;
        *scene = reloaded;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_schema::InMemoryAssetIo;
    use sim_world::SimConfig;

    #[test]
    fn scene_loader_parses_vfs_and_hot_reloads_on_bridge_event() {
        let mut vfs = InMemoryAssetIo::new();
        vfs.insert(
            "assets/scenes/demo.scene",
            br#"{
                "schema_version": 2,
                "scene_id": "demo",
                "actors": [{"id": "hero", "mesh_path": "assets/meshes/hero.gltf", "material_path": "assets/material_instances/hero.matinst", "transform": [1.0, 0.0, -2.0]}]
            }"#.to_vec(),
        ).unwrap();
        vfs.insert(
            "assets/material_instances/hero.matinst",
            br#"{"material_name":"pbr","material_parameters":{"textureBase":"assets/textures/hero.dds"}}"#.to_vec(),
        ).unwrap();
        vfs.insert(
            "assets/models/hero.model",
            br#"{"schema_version":2,"name":"hero","mesh_path":"assets/meshes/hero.gltf","colliders":[{"shape":"capsule","radius":0.4,"height":1.8,"layer":"char"}],"sockets":[{"name":"hand_r","bone":"hand_r","offset":[0,0,0.5]}]}"#.to_vec(),
        ).unwrap();

        let mut world = SimWorld::new(SimConfig::default());
        let mut loaded =
            SceneRuntimeLoader::load_from_vfs(&vfs, "assets/scenes/demo.scene", &mut world)
                .expect("scene loads from VFS");
        assert_eq!(loaded.scene_id, "demo");
        assert_eq!(loaded.actors.len(), 1);
        assert_eq!(
            loaded.actors[0].albedo_texture_path.as_deref(),
            Some("assets/textures/hero.dds")
        );
        assert_eq!(loaded.actors[0].colliders.len(), 1);
        assert_eq!(loaded.actors[0].sockets.len(), 1);

        let mut bridge = HotReloadBridge::new();
        assert!(
            !SceneRuntimeLoader::reload_if_dirty(&vfs, &mut bridge, &mut loaded, &mut world)
                .unwrap()
        );
        bridge.publish(
            "assets/material_instances/hero.matinst",
            "matinst",
            "abc",
            "/tmp/hero.matinst",
        );
        assert!(
            SceneRuntimeLoader::reload_if_dirty(&vfs, &mut bridge, &mut loaded, &mut world)
                .unwrap()
        );
        assert_eq!(loaded.reload_generation, 1);
    }
}
