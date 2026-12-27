//! `StoneAge @ 86d8e2d7` evolved NPC AI — 6 pure-CPU deterministic subsystems.

pub mod dna;
pub mod mind;
pub mod self_monitor;
pub mod synapse;
pub mod utility;
pub mod volition;

pub use dna::{AgentDna, AgentDnaPatch};
pub use mind::{
    BodyHistoryState, BubbleKind, NpcMind, OffMapSimState, SomaticState, StoryletBeat,
    StoryletDirector, StoryletTone,
};
pub use self_monitor::{ActionEpisodeTrace, InteroceptiveSnapshot, SelfMonitor};
pub use synapse::{ActionSynapseEdge, AffectDrive, AffectVector, NeuralMemoryGraph, SynapseEdge};
pub use utility::{
    ActionRhythmState, PlayPatternTracker, UtilityFactors, WardrobeDecision, evaluate_wardrobe_gift,
};
pub use volition::{
    RecentRefusalState, VolitionEvaluation, VolitionEvaluator, VolitionOutcome, VolitionReason,
    VolitionRequest,
};

use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Lightweight deterministic per-NPC tick record used by high-speed soak benchmarks (`50 × 100k`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FastNpcAgent {
    pub id: u32,
    pub affects: [f32; 8],
    pub fatigue: f32,
    pub distress: f32,
    pub bond: f32,
    pub active_choice: u8,
}

impl FastNpcAgent {
    pub fn from_seed(id: u32, seed: u64) -> Self {
        let mix = (u64::from(id) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ seed;
        let f = |shift: u32| (((mix >> shift) & 0xff) as f32) / 255.0;
        Self {
            id,
            affects: [
                0.2 + f(0) * 0.4,
                0.2 + f(8) * 0.4,
                0.2 + f(16) * 0.4,
                0.2 + f(24) * 0.4,
                0.2 + f(32) * 0.4,
                0.2 + f(40) * 0.4,
                0.2 + f(48) * 0.4,
                0.2 + f(56) * 0.4,
            ],
            fatigue: 0.1 + f(4) * 0.2,
            distress: 0.05 + f(12) * 0.15,
            bond: 0.4 + f(20) * 0.4,
            active_choice: 0,
        }
    }

    #[inline]
    pub fn step_pure(&self, tick: u64, dt_sec: f32) -> Self {
        let pulse = ((tick.wrapping_add(u64::from(self.id) * 17) % 120) as f32) / 120.0;
        let mut next = *self;
        for (i, a) in next.affects.iter_mut().enumerate() {
            let drift = (pulse - 0.5) * 0.02 * (1.0 + i as f32 * 0.08);
            *a = (*a * 0.999 + drift + 0.0005).clamp(0.0, 1.0);
        }
        next.fatigue =
            (next.fatigue + dt_sec * 0.015 * (1.0 - next.affects[6] * 0.4)).clamp(0.0, 1.0);
        if next.fatigue > 0.85 {
            next.fatigue *= 0.5;
            next.active_choice = 3; // Rest Sanctuary
        } else {
            let mut best_idx = 0usize;
            let mut best_val = -1.0_f32;
            for (i, &val) in next.affects.iter().take(4).enumerate() {
                if val > best_val {
                    best_val = val;
                    best_idx = i;
                }
            }
            next.active_choice = best_idx as u8;
        }
        next.distress = (next.distress * 0.998 + next.affects[7] * 0.002).clamp(0.0, 1.0);
        next
    }
}

/// Executes one deterministic batch step using `rayon` Read-Only Gather -> Sort -> Sequential Apply
/// when `parallel` is true, guaranteeing byte-identical state with sequential execution.
pub fn step_npc_batch_deterministic(
    agents: &mut [FastNpcAgent],
    tick: u64,
    dt_sec: f32,
    parallel: bool,
) {
    if parallel {
        let mut updated: Vec<FastNpcAgent> = agents
            .par_iter()
            .map(|a| a.step_pure(tick, dt_sec))
            .collect();
        updated.sort_by_key(|a| a.id);
        agents.copy_from_slice(&updated);
    } else {
        for a in agents.iter_mut() {
            *a = a.step_pure(tick, dt_sec);
        }
    }
}

/// Computes a deterministic BLAKE3 digest over a slice of [`FastNpcAgent`].
pub fn hash_npc_batch(agents: &[FastNpcAgent]) -> String {
    let mut hasher = blake3::Hasher::new();
    for a in agents {
        hasher.update(&a.id.to_le_bytes());
        for &v in &a.affects {
            let norm = if v == 0.0 { 0.0_f32 } else { v };
            hasher.update(&norm.to_le_bytes());
        }
        hasher.update(&a.fatigue.to_le_bytes());
        hasher.update(&a.distress.to_le_bytes());
        hasher.update(&a.bond.to_le_bytes());
        hasher.update(&[a.active_choice]);
    }
    hasher.finalize().to_hex().to_string()
}
