//! Deterministic `FrontierSim` integrating `SimPlugin`, `UtilityBrain`,
//! `StoryletDirector`, supply/demand economy, and `rayon` parallel balance sweeps.

pub use super::balance::{FrontierBalanceReport, run_parallel_balance};
use super::{FrontierCatalog, MarketState};
use core_ids::{AssetGuid, EntityId};
use core_math::{Aabb, SeededRng, Transform, Vec3};
use core_schema::{LookDevPostFxSettings, RenderFramePacket, TuningStore, UiDrawCmd};
use sim_kits::agent_ai::{
    ActionRhythmState, AffectDrive, AffectVector, NeuralMemoryGraph, PlayPatternTracker,
    StoryletBeat, StoryletDirector, StoryletTone, UtilityFactors,
};
fn should_equip_frontier_lantern(warmth_rating: f32, cold_severity: f32) -> bool {
    warmth_rating * (0.25 + cold_severity * 0.75) + 0.6 * 0.35 + 0.5 * 0.25 >= 0.65
}
use sim_world::{
    RenderMeshBinding, SimConfig, SimPhase, SimPlugin, SimSchedule, SimSystem, SimWorld,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct FrontierAiSystem(Arc<AtomicU64>);
impl SimSystem for FrontierAiSystem {
    fn id(&self) -> &str {
        "game_next::ai_decision"
    }
    fn phase(&self) -> SimPhase {
        SimPhase::AiDecision
    }
    fn run(&mut self, _world: &mut SimWorld) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

struct FrontierRulesSystem(Arc<AtomicU64>);
impl SimSystem for FrontierRulesSystem {
    fn id(&self) -> &str {
        "game_next::gameplay_rules"
    }
    fn phase(&self) -> SimPhase {
        SimPhase::GameplayRules
    }
    fn run(&mut self, _world: &mut SimWorld) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

struct FrontierPostSystem(Arc<AtomicU64>);
impl SimSystem for FrontierPostSystem {
    fn id(&self) -> &str {
        "game_next::post_reconcile"
    }
    fn phase(&self) -> SimPhase {
        SimPhase::PostSimReconcile
    }
    fn run(&mut self, _world: &mut SimWorld) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

pub struct FrontierPlugin {
    ai_counter: Arc<AtomicU64>,
    rules_counter: Arc<AtomicU64>,
    post_counter: Arc<AtomicU64>,
}

impl FrontierPlugin {
    pub fn new(
        ai_counter: Arc<AtomicU64>,
        rules_counter: Arc<AtomicU64>,
        post_counter: Arc<AtomicU64>,
    ) -> Self {
        Self {
            ai_counter,
            rules_counter,
            post_counter,
        }
    }
}

impl SimPlugin for FrontierPlugin {
    fn name(&self) -> &str {
        "game_next::frontier_plugin"
    }
    fn install(&self, _world: &mut SimWorld, schedule: &mut SimSchedule) {
        schedule.add_system(FrontierAiSystem(Arc::clone(&self.ai_counter)));
        schedule.add_system(FrontierRulesSystem(Arc::clone(&self.rules_counter)));
        schedule.add_system(FrontierPostSystem(Arc::clone(&self.post_counter)));
    }
}

pub struct FrontierSim {
    pub world: SimWorld,
    pub schedule: SimSchedule,
    pub catalog: FrontierCatalog,
    pub tuning: TuningStore,
    pub market: MarketState,
    pub rhythm: ActionRhythmState,
    pub graph: NeuralMemoryGraph,
    pub affects: AffectVector,
    pub storylets: StoryletDirector,
    pub play_patterns: PlayPatternTracker,
    pub rng: SeededRng,
    pub hp: f32,
    pub stamina: f32,
    pub gold: f32,
    pub morale: f32,
    pub relics_secured: u32,
    pub guardians_defeated: u32,
    pub tick: u64,
    pub alive: bool,
    pub inventory: BTreeMap<String, u32>,
    pub action_counts: BTreeMap<String, u32>,
    pub storylet_tone_counts: BTreeMap<String, u32>,
    pub lantern_gifted: bool,
    pub milestone_triggered: bool,
    pub explorer_entity: EntityId,
    pub merchant_entity: EntityId,
    pub guardian_entity: EntityId,
    pub obelisk_entity: EntityId,
    explorer_pos: Vec3,
    target_anchor: Vec3,
    post_invocations: Arc<AtomicU64>,
}

impl FrontierSim {
    pub fn new(catalog: FrontierCatalog, tuning: TuningStore, seed: u64) -> Self {
        let mut world = SimWorld::new(SimConfig {
            seed,
            fixed_dt_sec: 1.0 / 60.0,
        });
        let ai_counter = Arc::new(AtomicU64::new(0));
        let rules_counter = Arc::new(AtomicU64::new(0));
        let post_invocations = Arc::new(AtomicU64::new(0));
        let plugin = FrontierPlugin::new(ai_counter, rules_counter, Arc::clone(&post_invocations));
        let mut schedule = SimSchedule::new();
        schedule.install_plugin(&mut world, &plugin);

        let explorer_mesh = AssetGuid::from_logical_path("proc/frontier_explorer");
        let explorer_mat = AssetGuid::from_logical_path("mat/frontier_explorer");
        let merchant_mesh = AssetGuid::from_logical_path("proc/hearth_merchant");
        let merchant_mat = AssetGuid::from_logical_path("mat/hearth_merchant");
        let guardian_mesh = AssetGuid::from_logical_path("proc/ruin_guardian");
        let guardian_mat = AssetGuid::from_logical_path("mat/ruin_guardian");
        let obelisk_mesh = AssetGuid::from_logical_path("proc/sunstone_obelisk");
        let obelisk_mat = AssetGuid::from_logical_path("mat/sunstone_obelisk");

        let spawn = |w: &mut SimWorld, name: &str, mesh: AssetGuid, mat: AssetGuid, pos: Vec3| {
            let e = w.spawn_actor(name, Some(mesh), Transform::from_position(pos));
            w.insert_component(
                e,
                RenderMeshBinding {
                    mesh,
                    material: mat,
                    local_aabb: Aabb::UNIT,
                    transparent: false,
                },
            );
            e
        };

        let explorer_pos = Vec3::new(0.0, 0.0, -2.0);
        let explorer_entity = spawn(
            &mut world,
            "frontier_explorer",
            explorer_mesh,
            explorer_mat,
            explorer_pos,
        );
        let merchant_entity = spawn(
            &mut world,
            "hearth_merchant",
            merchant_mesh,
            merchant_mat,
            Vec3::new(-3.6, 0.0, -1.6),
        );
        let guardian_entity = spawn(
            &mut world,
            "ruin_guardian",
            guardian_mesh,
            guardian_mat,
            Vec3::new(4.2, 0.0, 3.6),
        );
        let obelisk_entity = spawn(
            &mut world,
            "sunstone_obelisk",
            obelisk_mesh,
            obelisk_mat,
            Vec3::new(0.8, 0.0, 4.4),
        );

        world.camera_mut().position = Vec3::new(-1.0, 6.2, -10.5);
        world.camera_mut().target = Vec3::new(0.5, 1.0, 1.2);

        let mut inventory = BTreeMap::new();
        inventory.insert("iron_pickaxe".to_owned(), 1);
        inventory.insert("guild_rations".to_owned(), 2);

        let market = MarketState::from_catalog(&catalog);
        let max_hp = catalog.rules.max_hp;
        let max_stamina = catalog.rules.max_stamina;
        let starting_gold = catalog.economy.starting_gold;

        let mut graph = NeuralMemoryGraph::default();
        graph.reinforce_action(AffectDrive::Mastery, "delve_ruins", 0.35, false);
        graph.reinforce_action(AffectDrive::Rest, "rest_hearth", 0.55, false);
        graph.reinforce_action(AffectDrive::Warmth, "gather_herbs", 0.25, false);

        Self {
            world,
            schedule,
            catalog,
            tuning,
            market,
            rhythm: ActionRhythmState {
                active_action: None,
                elapsed_sec: 0.0,
                commitment_plateau_sec: 2.0,
                inertia_bonus: 0.06,
                rest_sanctuary_active: false,
            },
            graph,
            affects: AffectVector::default(),
            storylets: StoryletDirector::default(),
            play_patterns: PlayPatternTracker::default(),
            rng: SeededRng::from_seed(seed),
            hp: max_hp,
            stamina: max_stamina,
            gold: starting_gold,
            morale: 0.72,
            relics_secured: 0,
            guardians_defeated: 0,
            tick: 0,
            alive: true,
            inventory,
            action_counts: BTreeMap::new(),
            storylet_tone_counts: BTreeMap::new(),
            lantern_gifted: false,
            milestone_triggered: false,
            explorer_entity,
            merchant_entity,
            guardian_entity,
            obelisk_entity,
            explorer_pos,
            target_anchor: explorer_pos,
            post_invocations,
        }
    }

    fn tune_f32(&self, group: &str, key: &str, default: f32) -> f32 {
        self.tuning
            .get(group, key)
            .and_then(|v| v.as_f64())
            .map(|v| v as f32)
            .unwrap_or(default)
    }

    pub fn plugin_invocations(&self) -> u64 {
        self.post_invocations.load(Ordering::Relaxed)
    }

    pub fn step_tick(&mut self, forced_action: Option<&str>) -> String {
        if !self.alive {
            return "fallen".to_owned();
        }
        self.tick += 1;
        let fatigue_rate =
            self.tune_f32("life", "fatigue_rate", self.catalog.rules.fatigue_per_tick);
        let guardian_dmg = self.tune_f32(
            "combat",
            "guardian_damage",
            self.catalog.rules.guardian_damage,
        );
        let scarcity_slope = self.tune_f32(
            "economy",
            "scarcity_slope",
            self.catalog.economy.scarcity_slope,
        );
        let delve_ambition = self.tune_f32("ai", "delve_ambition", 1.0);

        self.stamina = (self.stamina - fatigue_rate).clamp(0.0, self.catalog.rules.max_stamina);
        let fatigue_ratio = 1.0 - (self.stamina / self.catalog.rules.max_stamina);
        self.affects.set(AffectDrive::Rest, fatigue_ratio);
        self.affects
            .set(AffectDrive::Survival, (1.0 - self.morale).clamp(0.0, 1.0));
        self.affects.set(
            AffectDrive::Mastery,
            (0.45 + 0.35 * (delve_ambition - 0.5)).clamp(0.0, 1.0),
        );
        self.rhythm.rest_sanctuary_active = self.stamina < 18.0 || self.hp < 24.0;

        let chosen = if let Some(forced) = forced_action {
            forced.to_owned()
        } else {
            let hp_ratio = self.hp / self.catalog.rules.max_hp;
            let rations = self.inventory.get("guild_rations").copied().unwrap_or(0);
            let poultices = self.inventory.get("herb_poultice").copied().unwrap_or(0);
            let relics_inv = self.inventory.get("sunstone_relic").copied().unwrap_or(0);
            let can_forge_blade = self.inventory.contains_key("iron_pickaxe")
                && relics_inv > 0
                && !self.inventory.contains_key("ember_blade")
                && self.gold >= 18.0;
            let can_craft = can_forge_blade || (rations > 0 && poultices < 2 && self.gold >= 6.0);
            let can_trade = poultices > 0 || relics_inv > 1;
            let mut noise = || 0.80 + self.rng.next_f32() * 0.45;
            let candidates = [
                (
                    "gather_herbs",
                    UtilityFactors {
                        g_capability: 0.90,
                        m_growth: if rations < 2 { 1.35 } else { 0.65 },
                        m_goal: 0.90 * noise(),
                        m_memory: 1.0,
                        m_neural: 1.0,
                    },
                ),
                (
                    "delve_ruins",
                    UtilityFactors {
                        g_capability: 0.85,
                        m_growth: 0.95 + if can_forge_blade { -0.2 } else { 0.15 },
                        m_goal: (0.78 + hp_ratio * 0.35) * delve_ambition * noise(),
                        m_memory: 1.0,
                        m_neural: 1.0,
                    },
                ),
                (
                    "craft_gear",
                    UtilityFactors {
                        g_capability: 0.88,
                        m_growth: if can_forge_blade {
                            1.65
                        } else if can_craft {
                            1.28
                        } else {
                            0.18
                        },
                        m_goal: 0.92 * noise(),
                        m_memory: 1.0,
                        m_neural: 1.0,
                    },
                ),
                (
                    "trade_market",
                    UtilityFactors {
                        g_capability: 0.90,
                        m_growth: if can_trade {
                            if self.gold < 75.0 { 1.42 } else { 1.15 }
                        } else {
                            0.15
                        },
                        m_goal: 0.90 * noise(),
                        m_memory: 1.0,
                        m_neural: 1.0,
                    },
                ),
                (
                    "rest_hearth",
                    UtilityFactors {
                        g_capability: 0.95,
                        m_growth: 0.38 + fatigue_ratio * 1.45,
                        m_goal: 0.62 + (1.0 - hp_ratio) * 1.05,
                        m_memory: 1.0,
                        m_neural: 1.0,
                    },
                ),
            ];
            self.rhythm
                .select_action(&candidates, &self.affects, &self.graph, 0.25)
                .map(|(id, _)| id)
                .unwrap_or_else(|| "rest_hearth".to_owned())
        };

        *self.action_counts.entry(chosen.clone()).or_insert(0) += 1;
        self.play_patterns.observe(&chosen);

        if let Some(spec) = self.catalog.action(&chosen) {
            self.target_anchor = Vec3::from(spec.world_anchor);
        }

        // Resolve action economy / life / combat deterministically.
        match chosen.as_str() {
            "gather_herbs" => {
                *self
                    .inventory
                    .entry("guild_rations".to_owned())
                    .or_insert(0) += 1;
                self.stamina = (self.stamina - 1.2).max(0.0);
                self.morale = (self.morale + 0.02).min(1.0);
            }
            "craft_gear" => {
                let has_blade = self.inventory.contains_key("ember_blade");
                let relics = self.inventory.get("sunstone_relic").copied().unwrap_or(0);
                let rations = self.inventory.get("guild_rations").copied().unwrap_or(0);
                if !has_blade
                    && self.inventory.contains_key("iron_pickaxe")
                    && relics > 0
                    && self.gold >= 18.0
                {
                    *self
                        .inventory
                        .entry("sunstone_relic".to_owned())
                        .or_insert(0) -= 1;
                    self.gold -= 18.0;
                    self.inventory.insert("ember_blade".to_owned(), 1);
                } else if rations > 0 && self.gold >= 6.0 {
                    *self
                        .inventory
                        .entry("guild_rations".to_owned())
                        .or_insert(0) -= 1;
                    self.gold -= 6.0;
                    *self
                        .inventory
                        .entry("herb_poultice".to_owned())
                        .or_insert(0) += 1;
                }
            }
            "trade_market" => {
                let sell_id = if self.inventory.get("herb_poultice").copied().unwrap_or(0) > 0 {
                    Some("herb_poultice")
                } else if self.inventory.get("sunstone_relic").copied().unwrap_or(0) > 1 {
                    Some("sunstone_relic")
                } else {
                    None
                };
                if let Some(sid) = sell_id
                    && let Some(item) = self.catalog.item(sid)
                {
                    let price =
                        self.market
                            .price_for(item, &self.catalog.economy, Some(scarcity_slope));
                    let tax = price * self.catalog.economy.tax_rate;
                    *self.inventory.entry(sid.to_owned()).or_insert(0) -= 1;
                    self.gold += (price - tax).max(1.0);
                    self.market.record_trade(&item.id, false, tax);
                }
            }
            "delve_ruins" => {
                let weapon_bonus = if self.inventory.contains_key("ember_blade") {
                    0.55
                } else {
                    1.0
                };
                let incoming = guardian_dmg * weapon_bonus * (0.45 + self.rng.next_f32() * 0.65);
                self.hp = (self.hp - incoming).max(0.0);
                self.stamina = (self.stamina - 3.5).max(0.0);
                if self.hp <= 0.0 {
                    self.alive = false;
                } else if self.rng.next_f32() < 0.12 {
                    self.guardians_defeated += 1;
                    self.relics_secured += 1;
                    *self
                        .inventory
                        .entry("sunstone_relic".to_owned())
                        .or_insert(0) += 1;
                    self.gold += 8.0;
                    if !self.lantern_gifted && should_equip_frontier_lantern(0.85, 0.7) {
                        self.lantern_gifted = true;
                        *self
                            .inventory
                            .entry("frontier_lantern".to_owned())
                            .or_insert(0) += 1;
                    }
                }
            }
            _ => {
                if self.hp < 55.0 && self.inventory.get("herb_poultice").copied().unwrap_or(0) > 0 {
                    *self
                        .inventory
                        .entry("herb_poultice".to_owned())
                        .or_insert(0) -= 1;
                    self.hp = (self.hp + 20.0).min(self.catalog.rules.max_hp);
                }
                self.hp = (self.hp + 9.0).min(self.catalog.rules.max_hp);
                self.stamina = (self.stamina + 14.0).min(self.catalog.rules.max_stamina);
                self.rhythm.rest_sanctuary_active = false;
            }
        }

        // Storylet pacing every 24 ticks (1 expedition day); trigger Milestone beat once.
        if self
            .tick
            .is_multiple_of(u64::from(self.catalog.rules.ticks_per_day))
        {
            let danger = (1.0 - self.hp / self.catalog.rules.max_hp).clamp(0.0, 1.0);
            let milestone = self.relics_secured >= self.catalog.economy.target_relics
                && !self.milestone_triggered;
            if milestone {
                self.milestone_triggered = true;
            }
            let tone = self.storylets.choose_next_tone(danger, milestone);
            let key = match tone {
                StoryletTone::EverydayWarmth => "everyday_warmth",
                StoryletTone::Friction => "friction",
                StoryletTone::Milestone => "milestone",
                StoryletTone::Crisis => "crisis",
            };
            *self.storylet_tone_counts.entry(key.to_owned()).or_insert(0) += 1;
            if let Some(beat_spec) = self.catalog.storylets.iter().find(|s| s.tone == tone) {
                self.gold = (self.gold + beat_spec.gold_delta).max(0.0);
                self.hp = (self.hp + beat_spec.hp_delta).clamp(0.0, self.catalog.rules.max_hp);
                self.morale = (self.morale + beat_spec.morale_delta).clamp(0.0, 1.0);
                if self.hp <= 0.0 {
                    self.alive = false;
                }
                self.storylets.trigger(StoryletBeat {
                    id: beat_spec.id.clone(),
                    tone,
                    is_ambient_handoff: true,
                    released_actor_keys: BTreeSet::new(),
                    control_mode_locked: false,
                });
            }
        }

        // Smoothly steer explorer in 3D world toward active action anchor.
        let delta = self.target_anchor - self.explorer_pos;
        let len = delta.norm();
        if len > 0.05 {
            self.explorer_pos += (delta / len) * len.min(0.28);
        }
        let mut t = Transform::from_position(self.explorer_pos);
        t.position.y = (self.tick as f32 * 0.2).sin().abs() * 0.08;
        if let Some(mut tr) = self
            .world
            .get_component_mut::<Transform>(self.explorer_entity)
        {
            *tr = t;
        }

        self.schedule.step(&mut self.world);
        self.world.step();
        chosen
    }

    pub fn extract_render_packet(&self, alpha: f32) -> RenderFramePacket {
        let mut pkt = self.world.extract_render_packet(alpha);
        pkt.lookdev = LookDevPostFxSettings::default();
        let hp_frac = (self.hp / self.catalog.rules.max_hp).clamp(0.0, 1.0);
        let stam_frac = (self.stamina / self.catalog.rules.max_stamina).clamp(0.0, 1.0);
        pkt.ui_primitives.push(UiDrawCmd {
            rect_xywh: [20.0, 20.0, 180.0 * hp_frac, 14.0],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color_rgba: [0.88, 0.26, 0.24, 0.92],
            texture: None,
            layer: 1,
        });
        pkt.ui_primitives.push(UiDrawCmd {
            rect_xywh: [20.0, 40.0, 180.0 * stam_frac, 12.0],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color_rgba: [0.28, 0.78, 0.52, 0.92],
            texture: None,
            layer: 1,
        });
        pkt.ui_primitives.push(UiDrawCmd {
            rect_xywh: [20.0, 58.0, (self.gold * 1.4).clamp(24.0, 220.0), 12.0],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color_rgba: [0.95, 0.72, 0.20, 0.92],
            texture: None,
            layer: 1,
        });
        pkt
    }

    pub fn state_hash_blake3(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(self.world.state_hash().as_bytes());
        h.update(&self.hp.to_bits().to_le_bytes());
        h.update(&self.stamina.to_bits().to_le_bytes());
        h.update(&self.gold.to_bits().to_le_bytes());
        h.update(&self.relics_secured.to_le_bytes());
        h.update(&self.guardians_defeated.to_le_bytes());
        h.update(&[u8::from(self.alive)]);
        for (k, v) in &self.inventory {
            h.update(k.as_bytes());
            h.update(&v.to_le_bytes());
        }
        for (k, v) in &self.action_counts {
            h.update(k.as_bytes());
            h.update(&v.to_le_bytes());
        }
        h.finalize().to_hex().to_string()
    }
}
