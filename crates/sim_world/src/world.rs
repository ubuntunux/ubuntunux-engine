use crate::components::{ActorMeta, LinearVelocity, PrevTransform};
use crate::entity_map::EntityTable;
use crate::extract::extract_render_packet;
use crate::flight_recorder::FlightRecorder;
use crate::registry::{ComponentRegistry, normalize_json_negative_zero};
use crate::snapshot::{DryRunReport, WorldSnapshot};
use core_ids::{AssetGuid, EntityId};
use core_math::{SeededRng, Transform, UnitQuat, Vec3};
use core_schema::{
    CameraState, CommandReceipt, Diagnostic, EngineCommand, EngineQuery, EntitySnapshotDto,
    EnvironmentFrameState, FlightRecorderEventKind, QueryResponse, RenderFramePacket, TuningStore,
    WorldSummaryData,
};
use serde::{Serialize, de::DeserializeOwned};

#[derive(Clone, Debug, PartialEq)]
pub struct SimConfig {
    pub seed: u64,
    pub fixed_dt_sec: f32,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            seed: 0x5EED_2026,
            fixed_dt_sec: 1.0 / 60.0,
        }
    }
}

/// Pure deterministic World-as-Value simulation container wrapping `hecs::World`
/// and `slotmap`-backed `EntityTable`. Contains zero GPU/window/audio/IO deps.
pub struct SimWorld {
    config: SimConfig,
    tick: u64,
    rng: SeededRng,
    active_scene: Option<AssetGuid>,
    camera: CameraState,
    environment: EnvironmentFrameState,
    tuning: TuningStore,
    registry: ComponentRegistry,
    entities: EntityTable,
    ecs: hecs::World,
    flight_recorder: FlightRecorder,
}

impl std::fmt::Debug for SimWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimWorld")
            .field("config", &self.config)
            .field("tick", &self.tick)
            .field("active_scene", &self.active_scene)
            .field("entity_count", &self.entities.alive_count())
            .field("registry", &self.registry)
            .finish()
    }
}

impl Clone for SimWorld {
    fn clone(&self) -> Self {
        let mut dst_ecs = hecs::World::new();
        let (dst_entities, pairs) = self.entities.rebuild_for_clone(&mut dst_ecs);
        for (src_e, dst_e) in pairs {
            self.registry
                .clone_entity_components(&self.ecs, src_e, &mut dst_ecs, dst_e);
        }
        Self {
            config: self.config.clone(),
            tick: self.tick,
            rng: self.rng.clone(),
            active_scene: self.active_scene,
            camera: self.camera.clone(),
            environment: self.environment.clone(),
            tuning: self.tuning.clone(),
            registry: self.registry.clone(),
            entities: dst_entities,
            ecs: dst_ecs,
            flight_recorder: self.flight_recorder.clone(),
        }
    }
}

impl Default for SimWorld {
    fn default() -> Self {
        Self::new(SimConfig::default())
    }
}

impl SimWorld {
    pub fn new(config: SimConfig) -> Self {
        let rng = SeededRng::from_seed(config.seed);
        Self {
            config,
            tick: 0,
            rng,
            active_scene: None,
            camera: CameraState::default(),
            environment: EnvironmentFrameState::default(),
            tuning: TuningStore::new(),
            registry: ComponentRegistry::with_core_components(),
            entities: EntityTable::new(),
            ecs: hecs::World::new(),
            flight_recorder: FlightRecorder::default(),
        }
    }

    pub fn config(&self) -> &SimConfig {
        &self.config
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn rng_mut(&mut self) -> &mut SeededRng {
        &mut self.rng
    }

    pub fn active_scene(&self) -> Option<AssetGuid> {
        self.active_scene
    }

    pub fn camera(&self) -> &CameraState {
        &self.camera
    }

    pub fn camera_mut(&mut self) -> &mut CameraState {
        &mut self.camera
    }

    pub fn environment(&self) -> &EnvironmentFrameState {
        &self.environment
    }

    pub fn environment_mut(&mut self) -> &mut EnvironmentFrameState {
        &mut self.environment
    }

    pub fn tuning(&self) -> &TuningStore {
        &self.tuning
    }

    pub fn flight_recorder(&self) -> &FlightRecorder {
        &self.flight_recorder
    }

    pub fn record_flight_event(
        &mut self,
        category: impl Into<String>,
        entity: Option<EntityId>,
        payload: serde_json::Value,
    ) {
        self.flight_recorder
            .record_custom(self.tick, category, entity, payload);
    }

    pub(crate) fn entities_table(&self) -> &EntityTable {
        &self.entities
    }

    pub(crate) fn ecs_world(&self) -> &hecs::World {
        &self.ecs
    }

    pub fn register_component<C>(&mut self, name: &str)
    where
        C: hecs::Component + Clone + Serialize + DeserializeOwned,
    {
        self.registry.register::<C>(name);
    }

    pub fn spawn_empty(&mut self) -> EntityId {
        let ecs_entity = self.ecs.spawn(());
        self.entities.alloc(ecs_entity)
    }

    pub fn spawn_actor(
        &mut self,
        name: impl Into<String>,
        archetype: Option<AssetGuid>,
        transform: Transform,
    ) -> EntityId {
        let name_str = name.into();
        let ecs_entity = self.ecs.spawn((
            ActorMeta {
                name: name_str.clone(),
                archetype,
            },
            transform,
            PrevTransform(transform),
        ));
        let id = self.entities.alloc(ecs_entity);
        self.flight_recorder.record(
            self.tick,
            FlightRecorderEventKind::EntitySpawned {
                entity: id,
                name: name_str,
            },
        );
        id
    }

    pub fn despawn(&mut self, entity: EntityId) -> bool {
        let Some(ecs_entity) = self.entities.free(entity) else {
            return false;
        };
        let removed = self.ecs.despawn(ecs_entity).is_ok();
        if removed {
            self.flight_recorder.record(
                self.tick,
                FlightRecorderEventKind::EntityDespawned { entity },
            );
        }
        removed
    }

    pub fn is_alive(&self, entity: EntityId) -> bool {
        self.entities.is_alive(entity)
    }

    pub fn entity_count(&self) -> usize {
        self.entities.alive_count()
    }

    pub fn entities_ordered(&self) -> Vec<EntityId> {
        self.entities.iter_canonical().map(|(id, _)| id).collect()
    }

    pub fn insert_component<C: hecs::Component>(&mut self, entity: EntityId, component: C) -> bool {
        let Some(ecs_entity) = self.entities.resolve(entity) else {
            return false;
        };
        self.ecs.insert_one(ecs_entity, component).is_ok()
    }

    pub fn get_component<C: hecs::Component>(&self, entity: EntityId) -> Option<hecs::Ref<'_, C>> {
        let ecs_entity = self.entities.resolve(entity)?;
        self.ecs.get::<&C>(ecs_entity).ok()
    }

    pub fn get_component_mut<C: hecs::Component>(
        &mut self,
        entity: EntityId,
    ) -> Option<hecs::RefMut<'_, C>> {
        let ecs_entity = self.entities.resolve(entity)?;
        self.ecs.get::<&mut C>(ecs_entity).ok()
    }

    pub fn remove_component<C: hecs::Component>(&mut self, entity: EntityId) -> Option<C> {
        let ecs_entity = self.entities.resolve(entity)?;
        self.ecs.remove_one::<C>(ecs_entity).ok()
    }

    /// Advances simulation by one deterministic fixed timestep in canonical entity order.
    pub fn step(&mut self) {
        let dt = self.config.fixed_dt_sec;
        let ordered: Vec<hecs::Entity> = self.entities.iter_canonical().map(|(_, e)| e).collect();

        for ecs_entity in ordered {
            let current = self.ecs.get::<&Transform>(ecs_entity).ok().map(|t| *t);
            let Some(mut tf) = current else {
                continue;
            };
            let prev = tf;
            if let Ok(vel) = self.ecs.get::<&LinearVelocity>(ecs_entity) {
                tf.position += vel.linear * dt;
                normalize_vec3_zero(&mut tf.position);
                if vel.yaw_rate_rad_per_sec != 0.0 {
                    let delta_yaw =
                        UnitQuat::from_axis_angle(&Vec3::y_axis(), vel.yaw_rate_rad_per_sec * dt);
                    tf.rotation = (delta_yaw * tf.unit_rotation()).into_inner();
                }
            }
            let _ = self.ecs.insert(ecs_entity, (PrevTransform(prev), tf));
        }

        self.tick += 1;
        self.flight_recorder.record(
            self.tick,
            FlightRecorderEventKind::TickAdvanced {
                entity_count: self.entities.alive_count(),
            },
        );
    }

    pub fn step_n(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.step();
        }
    }

    pub fn apply_command(&mut self, command_index: usize, cmd: &EngineCommand) -> CommandReceipt {
        let receipt = self.execute_command_inner(command_index, cmd);
        self.flight_recorder.record(
            self.tick,
            FlightRecorderEventKind::CommandApplied {
                command_index,
                command_kind: command_kind_name(cmd).to_owned(),
                applied: receipt.applied,
                spawned_entity: receipt.spawned_entity,
            },
        );
        receipt
    }

    fn execute_command_inner(
        &mut self,
        command_index: usize,
        cmd: &EngineCommand,
    ) -> CommandReceipt {
        match cmd {
            EngineCommand::LoadScene { scene } => {
                self.active_scene = Some(*scene);
                ok_receipt(command_index, None)
            }
            EngineCommand::SpawnActor {
                name,
                archetype,
                transform,
            } => {
                let id = self.spawn_actor(name.clone(), *archetype, *transform);
                ok_receipt(command_index, Some(id))
            }
            EngineCommand::DespawnActor { entity } => {
                if self.despawn(*entity) {
                    ok_receipt(command_index, None)
                } else {
                    err_receipt(
                        command_index,
                        Diagnostic::error(
                            "ENTITY_NOT_FOUND",
                            format!("entity:{}:{}", entity.index, entity.generation),
                            "Cannot despawn missing or stale entity handle",
                            "Query `list_entities` to obtain a live EntityId before despawning.",
                        ),
                    )
                }
            }
            EngineCommand::SetTransform { entity, transform } => {
                if self.insert_component(*entity, *transform) {
                    ok_receipt(command_index, None)
                } else {
                    err_receipt(
                        command_index,
                        Diagnostic::error(
                            "ENTITY_NOT_FOUND",
                            format!("entity:{}:{}", entity.index, entity.generation),
                            "Cannot set transform on missing or stale entity handle",
                            "Ensure the entity is alive before issuing SetTransform.",
                        ),
                    )
                }
            }
            EngineCommand::PatchComponent {
                entity,
                component,
                patch,
            } => {
                let Some(ecs_entity) = self.entities.resolve(*entity) else {
                    return err_receipt(
                        command_index,
                        Diagnostic::error(
                            "ENTITY_NOT_FOUND",
                            format!("entity:{}:{}", entity.index, entity.generation),
                            "Cannot patch component on missing or stale entity handle",
                            "Query `list_entities` for valid entity IDs.",
                        ),
                    );
                };
                match self
                    .registry
                    .patch_entity(&mut self.ecs, ecs_entity, component, patch)
                {
                    Ok(()) => ok_receipt(command_index, None),
                    Err(err) => err_receipt(
                        command_index,
                        Diagnostic::error(
                            "COMPONENT_PATCH_FAILED",
                            format!("entity:{}:{}::{component}", entity.index, entity.generation),
                            err.to_string(),
                            "Verify the component name is registered and patch fields match its schema.",
                        ),
                    ),
                }
            }
            EngineCommand::SetTuningParam { group, key, value } => {
                self.tuning.set(group.clone(), key.clone(), value.clone());
                ok_receipt(command_index, None)
            }
            EngineCommand::HotReloadAsset { guid } => CommandReceipt {
                command_index,
                applied: true,
                spawned_entity: None,
                diagnostics: vec![Diagnostic::info(
                    "HOT_RELOAD_DEFERRED",
                    guid.to_hex(),
                    "Asset reload acknowledged by SimWorld; Layer 2 resource shell performs GPU/audio swap.",
                )],
            },
            EngineCommand::StepSimulation { ticks } => {
                self.step_n(*ticks);
                ok_receipt(command_index, None)
            }
            EngineCommand::ResetSimulation { seed } => {
                let next_seed = seed.unwrap_or(self.config.seed);
                let mut cfg = self.config.clone();
                cfg.seed = next_seed;
                let reg = self.registry.clone();
                *self = Self::new(cfg);
                self.registry = reg;
                ok_receipt(command_index, None)
            }
        }
    }

    pub fn apply_commands(&mut self, commands: &[EngineCommand]) -> Vec<CommandReceipt> {
        commands
            .iter()
            .enumerate()
            .map(|(i, cmd)| self.apply_command(i, cmd))
            .collect()
    }

    pub fn query(&self, query: &EngineQuery) -> QueryResponse {
        match query {
            EngineQuery::WorldSummary => QueryResponse::WorldSummary(WorldSummaryData {
                tick: self.tick,
                fixed_dt_sec: self.config.fixed_dt_sec,
                seed: self.config.seed,
                entity_count: self.entity_count(),
                active_scene: self.active_scene,
                state_hash_blake3: self.state_hash(),
            }),
            EngineQuery::ListEntities => QueryResponse::EntityList {
                entities: self.entities_ordered(),
            },
            EngineQuery::InspectEntity { entity } => {
                let Some(ecs_entity) = self.entities.resolve(*entity) else {
                    return QueryResponse::Error {
                        diagnostic: Diagnostic::error(
                            "ENTITY_NOT_FOUND",
                            format!("entity:{}:{}", entity.index, entity.generation),
                            "Cannot inspect missing or stale entity handle",
                            "Use `list_entities` to fetch currently alive entity handles.",
                        ),
                    };
                };
                QueryResponse::EntitySnapshot(EntitySnapshotDto {
                    entity: *entity,
                    components: self.registry.inspect_entity(&self.ecs, ecs_entity),
                })
            }
            EngineQuery::GetTuningParams { group } => QueryResponse::TuningParams {
                groups: self.tuning.snapshot_groups(group.as_deref()),
            },
            EngineQuery::CaptureFramePacket { alpha } => {
                QueryResponse::FramePacket(Box::new(self.extract_render_packet(*alpha)))
            }
        }
    }

    /// Computes a deterministic 64-char lowercase hex BLAKE3 hash of the entire world state.
    pub fn state_hash(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.config.seed.to_le_bytes());
        hasher.update(
            &normalize_f32_zero(self.config.fixed_dt_sec)
                .to_bits()
                .to_le_bytes(),
        );
        hasher.update(&self.tick.to_le_bytes());
        for word in self.rng.state() {
            hasher.update(&word.to_le_bytes());
        }
        match self.active_scene {
            Some(guid) => {
                hasher.update(&[1]);
                hasher.update(guid.as_bytes());
            }
            None => {
                hasher.update(&[0]);
            }
        }
        hash_json_canonical(&mut hasher, &self.camera);
        hash_json_canonical(&mut hasher, &self.environment);
        hash_json_canonical(&mut hasher, &self.tuning);

        for (generation, alive) in self.entities.slot_generations() {
            hasher.update(&generation.to_le_bytes());
            hasher.update(&[u8::from(alive)]);
        }
        for idx in self.entities.free_list_sorted() {
            hasher.update(&idx.to_le_bytes());
        }

        for (id, ecs_entity) in self.entities.iter_canonical() {
            hasher.update(&id.index.to_le_bytes());
            hasher.update(&id.generation.to_le_bytes());
            self.registry
                .hash_entity_components(&self.ecs, ecs_entity, &mut hasher);
        }

        hasher.finalize().to_hex().to_string()
    }

    pub fn snapshot(&self) -> WorldSnapshot {
        WorldSnapshot {
            world: self.clone(),
            captured_tick: self.tick,
            state_hash: self.state_hash(),
        }
    }

    pub fn restore(&mut self, snapshot: &WorldSnapshot) {
        *self = snapshot.world.clone();
    }

    /// Executes `commands` and advances `ticks` on an isolated clone without mutating `self`.
    pub fn dry_run(&self, commands: &[EngineCommand], ticks: u32) -> DryRunReport {
        let pre_tick = self.tick;
        let pre_hash = self.state_hash();
        let entity_count_before = self.entity_count();

        let mut scratch = self.clone();
        let receipts = scratch.apply_commands(commands);
        let mut diagnostics = Vec::new();
        for receipt in &receipts {
            diagnostics.extend(receipt.diagnostics.iter().cloned());
        }
        scratch.step_n(ticks);

        DryRunReport {
            pre_tick,
            post_tick: scratch.tick,
            pre_hash,
            post_hash: scratch.state_hash(),
            entity_count_before,
            entity_count_after: scratch.entity_count(),
            receipts,
            diagnostics,
        }
    }

    /// Extracts an immutable `RenderFramePacket` in canonical entity order.
    pub fn extract_render_packet(&self, alpha: f32) -> RenderFramePacket {
        extract_render_packet(self, alpha)
    }
}

fn command_kind_name(cmd: &EngineCommand) -> &'static str {
    match cmd {
        EngineCommand::LoadScene { .. } => "load_scene",
        EngineCommand::SpawnActor { .. } => "spawn_actor",
        EngineCommand::DespawnActor { .. } => "despawn_actor",
        EngineCommand::SetTransform { .. } => "set_transform",
        EngineCommand::PatchComponent { .. } => "patch_component",
        EngineCommand::SetTuningParam { .. } => "set_tuning_param",
        EngineCommand::HotReloadAsset { .. } => "hot_reload_asset",
        EngineCommand::StepSimulation { .. } => "step_simulation",
        EngineCommand::ResetSimulation { .. } => "reset_simulation",
    }
}

fn ok_receipt(command_index: usize, spawned_entity: Option<EntityId>) -> CommandReceipt {
    CommandReceipt {
        command_index,
        applied: true,
        spawned_entity,
        diagnostics: Vec::new(),
    }
}

fn err_receipt(command_index: usize, diagnostic: Diagnostic) -> CommandReceipt {
    CommandReceipt {
        command_index,
        applied: false,
        spawned_entity: None,
        diagnostics: vec![diagnostic],
    }
}

#[inline]
fn normalize_f32_zero(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

#[inline]
fn normalize_vec3_zero(v: &mut Vec3) {
    v.x = normalize_f32_zero(v.x);
    v.y = normalize_f32_zero(v.y);
    v.z = normalize_f32_zero(v.z);
}

fn hash_json_canonical<T: Serialize>(hasher: &mut blake3::Hasher, value: &T) {
    let mut json = serde_json::to_value(value).expect("world state must serialize");
    normalize_json_negative_zero(&mut json);
    let bytes = serde_json::to_vec(&json).expect("canonical JSON must encode");
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(&bytes);
}
