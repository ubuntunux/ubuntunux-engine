//! Fixed 8-phase deterministic plugin schedule (`ADR-009`).

use crate::SimWorld;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Canonical 8 deterministic simulation phases executed in exact ordinal order.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SimPhase {
    InputIngest = 0,
    PreSimSnap = 1,
    AiPerception = 2,
    AiDecision = 3,
    GameplayRules = 4,
    MotorAndPhysics = 5,
    PostSimReconcile = 6,
    FrameExtract = 7,
}

impl SimPhase {
    pub const ALL: [SimPhase; 8] = [
        Self::InputIngest,
        Self::PreSimSnap,
        Self::AiPerception,
        Self::AiDecision,
        Self::GameplayRules,
        Self::MotorAndPhysics,
        Self::PostSimReconcile,
        Self::FrameExtract,
    ];
}

/// Runtime telemetry snapshot for one registered schedule system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SystemStats {
    pub id: String,
    pub phase: SimPhase,
    pub enabled: bool,
    pub invocations: u64,
}

/// Single deterministic simulation system attached to a [`SimPhase`].
pub trait SimSystem: Send {
    fn id(&self) -> &str;
    fn phase(&self) -> SimPhase;
    fn run(&mut self, world: &mut SimWorld);
}

/// Modular feature/game plugin registering components, resources, and systems (`ADR-009`).
pub trait SimPlugin {
    fn name(&self) -> &str;
    fn install(&self, world: &mut SimWorld, schedule: &mut SimSchedule);
}

struct RegisteredSystem {
    system: Box<dyn SimSystem>,
    phase: SimPhase,
    order: usize,
    enabled: bool,
    invocations: u64,
}

/// Deterministic 8-phase scheduler with per-system runtime ON/OFF toggles.
#[derive(Default)]
pub struct SimSchedule {
    systems: Vec<RegisteredSystem>,
    installed_plugins: Vec<String>,
}

impl SimSchedule {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn install_plugin(&mut self, world: &mut SimWorld, plugin: &dyn SimPlugin) {
        self.installed_plugins.push(plugin.name().to_owned());
        plugin.install(world, self);
    }

    pub fn installed_plugins(&self) -> &[String] {
        &self.installed_plugins
    }

    pub fn add_system<S: SimSystem + 'static>(&mut self, system: S) {
        let phase = system.phase();
        let order = self.systems.len();
        self.systems.push(RegisteredSystem {
            system: Box::new(system),
            phase,
            order,
            enabled: true,
            invocations: 0,
        });
        self.systems.sort_by_key(|s| (s.phase, s.order));
    }

    /// Enables or disables a system by its unique ID at runtime. Returns `true` if found.
    pub fn set_system_enabled(&mut self, id: &str, enabled: bool) -> bool {
        if let Some(entry) = self.systems.iter_mut().find(|s| s.system.id() == id) {
            entry.enabled = enabled;
            true
        } else {
            false
        }
    }

    /// Executes every enabled system across all 8 phases in deterministic order.
    pub fn step(&mut self, world: &mut SimWorld) {
        for entry in &mut self.systems {
            if entry.enabled {
                entry.system.run(world);
                entry.invocations += 1;
            }
        }
    }

    pub fn stats(&self) -> Vec<SystemStats> {
        self.systems
            .iter()
            .map(|s| SystemStats {
                id: s.system.id().to_owned(),
                phase: s.phase,
                enabled: s.enabled,
                invocations: s.invocations,
            })
            .collect()
    }
}
