use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 8 latent hormone-like `AffectDrive` channels connecting stimuli to desires.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AffectDrive {
    Survival = 0,
    Safety = 1,
    Warmth = 2,
    Bond = 3,
    Caregiving = 4,
    Mastery = 5,
    Rest = 6,
    Distress = 7,
}

impl AffectDrive {
    pub const ALL: [Self; 8] = [
        Self::Survival,
        Self::Safety,
        Self::Warmth,
        Self::Bond,
        Self::Caregiving,
        Self::Mastery,
        Self::Rest,
        Self::Distress,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AffectVector {
    pub values: [f32; 8],
}

impl AffectVector {
    #[inline]
    pub fn get(&self, drive: AffectDrive) -> f32 {
        self.values[drive as usize]
    }

    #[inline]
    pub fn set(&mut self, drive: AffectDrive, val: f32) {
        self.values[drive as usize] = val.clamp(0.0, 1.0);
    }

    pub fn decay_toward_baseline(&mut self, rate: f32) {
        let keep = (1.0 - rate.clamp(0.0, 1.0)).max(0.0);
        for v in &mut self.values {
            *v *= keep;
        }
    }
}

/// Signed `stimulus -> AffectDrive` edge supporting habituation and permanent `LTP`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SynapseEdge {
    pub weight: f32,
    pub habituation: f32,
    pub is_permanent: bool,
}

/// Signed `AffectDrive -> action/desire` edge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActionSynapseEdge {
    pub weight: f32,
    pub is_permanent: bool,
}

/// Deterministic `NeuralMemoryGraph` with habituation, sleep pruning, and permanent `LTP`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NeuralMemoryGraph {
    pub stim_edges: BTreeMap<(String, AffectDrive), SynapseEdge>,
    pub action_edges: BTreeMap<(AffectDrive, String), ActionSynapseEdge>,
}

impl NeuralMemoryGraph {
    pub fn reinforce_stimulus(
        &mut self,
        stimulus: impl Into<String>,
        drive: AffectDrive,
        delta: f32,
        permanent_ltp: bool,
    ) {
        let key = (stimulus.into(), drive);
        let edge = self.stim_edges.entry(key).or_insert(SynapseEdge {
            weight: 0.0,
            habituation: 0.0,
            is_permanent: false,
        });
        let atten = 1.0 - edge.habituation.clamp(0.0, 0.85);
        edge.weight = (edge.weight + delta * atten).clamp(-1.0, 1.0);
        edge.habituation = (edge.habituation + 0.04).min(0.85);
        if permanent_ltp {
            edge.is_permanent = true;
        }
    }

    pub fn reinforce_action(
        &mut self,
        drive: AffectDrive,
        action: impl Into<String>,
        delta: f32,
        permanent_ltp: bool,
    ) {
        let key = (drive, action.into());
        let edge = self.action_edges.entry(key).or_insert(ActionSynapseEdge {
            weight: 0.0,
            is_permanent: false,
        });
        edge.weight = (edge.weight + delta).clamp(-1.0, 1.0);
        if permanent_ltp {
            edge.is_permanent = true;
        }
    }

    pub fn evaluate_stimulus(&self, stimulus: &str, out: &mut AffectVector) {
        for drive in AffectDrive::ALL {
            if let Some(edge) = self.stim_edges.get(&(stimulus.to_owned(), drive)) {
                let eff = edge.weight * (1.0 - edge.habituation * 0.5);
                let next = (out.get(drive) + eff).clamp(0.0, 1.0);
                out.set(drive, next);
            }
        }
    }

    pub fn action_neural_multiplier(&self, affects: &AffectVector, action: &str) -> f32 {
        let mut bias = 0.0_f32;
        for drive in AffectDrive::ALL {
            if let Some(edge) = self.action_edges.get(&(drive, action.to_owned())) {
                bias += affects.get(drive) * edge.weight;
            }
        }
        (1.0 + bias).clamp(0.2, 2.5)
    }

    /// Sleep consolidation: relaxes habituation and prunes weak non-permanent synapses while keeping `LTP`.
    pub fn sleep_prune(&mut self, min_abs_weight: f32) -> usize {
        let before = self.stim_edges.len() + self.action_edges.len();
        self.stim_edges.retain(|_, e| {
            e.habituation = (e.habituation * 0.35).max(0.0);
            e.is_permanent || e.weight.abs() >= min_abs_weight
        });
        self.action_edges
            .retain(|_, e| e.is_permanent || e.weight.abs() >= min_abs_weight);
        before.saturating_sub(self.stim_edges.len() + self.action_edges.len())
    }
}
