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
pub struct SceneEnvironmentDto {
    #[serde(default = "default_tod")]
    pub time_of_day_hours: f32,
    #[serde(default = "default_sun_dir")]
    pub sun_direction: [f32; 3],
    #[serde(default = "default_sun_color")]
    pub sun_color: [f32; 3],
    #[serde(default = "default_one")]
    pub sun_intensity: f32,
    #[serde(default = "default_moon_color")]
    pub moon_color: [f32; 3],
    #[serde(default = "default_cloud_cov")]
    pub cloud_coverage: f32,
    #[serde(default = "default_fog_density")]
    pub fog_density: f32,
    #[serde(default = "default_fog_tint")]
    pub fog_tint: [f32; 3],
    #[serde(default = "default_fog_start")]
    pub fog_start_distance: f32,
    #[serde(default = "default_ground_bounce")]
    pub ground_bounce_albedo: [f32; 3],
    #[serde(default = "default_wind_dir")]
    pub wind_direction: [f32; 2],
    #[serde(default = "default_wind_strength")]
    pub wind_strength: f32,
    #[serde(default = "default_one")]
    pub wind_speed: f32,
    #[serde(default)]
    pub wetness: f32,
    #[serde(default)]
    pub rain_intensity: f32,
    #[serde(default = "default_moon_phase")]
    pub moon_phase: f32,
    #[serde(default = "default_eclipse_progress")]
    pub eclipse_progress: f32,
    #[serde(default)]
    pub eclipse_totality: f32,
    #[serde(default)]
    pub ocean_enabled: bool,
    #[serde(default)]
    pub sea_level_y: f32,
}

impl Default for SceneEnvironmentDto {
    fn default() -> Self {
        Self {
            time_of_day_hours: default_tod(),
            sun_direction: default_sun_dir(),
            sun_color: default_sun_color(),
            sun_intensity: 1.0,
            moon_color: default_moon_color(),
            cloud_coverage: default_cloud_cov(),
            fog_density: default_fog_density(),
            fog_tint: default_fog_tint(),
            fog_start_distance: default_fog_start(),
            ground_bounce_albedo: default_ground_bounce(),
            wind_direction: default_wind_dir(),
            wind_strength: default_wind_strength(),
            wind_speed: 1.0,
            wetness: 0.0,
            rain_intensity: 0.0,
            moon_phase: default_moon_phase(),
            eclipse_progress: default_eclipse_progress(),
            eclipse_totality: 0.0,
            ocean_enabled: false,
            sea_level_y: 0.0,
        }
    }
}

impl SceneEnvironmentDto {
    pub fn to_environment_frame_state(&self) -> core_schema::EnvironmentFrameState {
        core_schema::EnvironmentFrameState {
            time_of_day_hours: self.time_of_day_hours,
            sun_direction: Vec3::from(self.sun_direction),
            sun_intensity: self.sun_intensity,
            fog_density: self.fog_density,
            ocean_enabled: self.ocean_enabled,
            sea_level_y: self.sea_level_y,
            sun_color: self.sun_color,
            moon_color: self.moon_color,
            cloud_coverage: self.cloud_coverage,
            fog_tint: self.fog_tint,
            fog_start_distance: self.fog_start_distance,
            ground_bounce_albedo: self.ground_bounce_albedo,
            wind_direction: self.wind_direction,
            wind_strength: self.wind_strength,
            wind_speed: self.wind_speed,
            wetness: self.wetness,
            rain_intensity: self.rain_intensity,
            moon_phase: self.moon_phase,
            eclipse_progress: self.eclipse_progress,
            eclipse_totality: self.eclipse_totality,
        }
    }
}

fn default_tod() -> f32 {
    10.5
}
fn default_sun_dir() -> [f32; 3] {
    [0.45, 0.78, 0.43]
}
fn default_sun_color() -> [f32; 3] {
    [1.25, 1.18, 1.06]
}
fn default_moon_color() -> [f32; 3] {
    [0.085, 0.105, 0.165]
}
fn default_cloud_cov() -> f32 {
    0.58
}
fn default_fog_density() -> f32 {
    0.0020
}
fn default_fog_tint() -> [f32; 3] {
    [0.42, 0.62, 0.88]
}
fn default_fog_start() -> f32 {
    35.0
}
fn default_ground_bounce() -> [f32; 3] {
    [0.46, 0.42, 0.28]
}
fn default_wind_dir() -> [f32; 2] {
    [1.0, 0.0]
}
fn default_wind_strength() -> f32 {
    0.30
}
fn default_moon_phase() -> f32 {
    0.5
}
fn default_eclipse_progress() -> f32 {
    2.0
}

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
    pub environment: Option<SceneEnvironmentDto>,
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
    pub environment: SceneEnvironmentDto,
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
                    .or_else(|| mat.material_parameters.get("albedo_texture"))
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                for key in [
                    "textureBase",
                    "textureNormal",
                    "textureMaterial",
                    "textureEmissive",
                    "albedo_texture",
                    "normal_texture",
                    "orm_texture",
                    "emissive_texture",
                ] {
                    if let Some(p) = mat.material_parameters.get(key).and_then(|v| v.as_str()) {
                        tracked_paths.push(p.to_owned());
                    }
                }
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
            environment: dto.environment.unwrap_or_default(),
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

    #[test]
    fn asset_layer_project_override_shadows_engine_base_matinst() {
        use crate::vfs::open_project_vfs;
        use std::fs;
        let base = std::env::temp_dir().join(format!("ubx_layer_ov_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let eng_dir = base.join("engine/assets/material_instances");
        let game_dir = base.join("game/assets/material_instances");
        fs::create_dir_all(&eng_dir).unwrap();
        fs::create_dir_all(&game_dir).unwrap();
        fs::write(
            base.join("engine/asset_layer.json"),
            r#"{"schema_version":1,"layer_id":"engine","kind":"engine","mounts":[{"prefix":"assets","dir":"assets"}],"source_dir":"assets_src","parents":[],"allowed_overrides":[]}"#,
        )
        .unwrap();
        fs::write(
            base.join("game/asset_layer.json"),
            r#"{"schema_version":1,"layer_id":"game","kind":"game","mounts":[{"prefix":"assets","dir":"assets"}],"source_dir":"assets_src","parents":["../engine"],"allowed_overrides":["assets/material_instances/rock.matinst"]}"#,
        )
        .unwrap();
        fs::write(eng_dir.join("rock.matinst"), br#"{"roughness":0.9}"#).unwrap();
        fs::write(game_dir.join("rock.matinst"), br#"{"roughness":0.35}"#).unwrap();

        let (vfs, _stack) = open_project_vfs(&base.join("game")).expect("open layer stack");
        let bytes = vfs
            .read_bytes("assets/material_instances/rock.matinst")
            .expect("read overridden matinst");
        assert!(String::from_utf8_lossy(&bytes).contains("0.35"));
        let _ = fs::remove_dir_all(&base);
    }
}
