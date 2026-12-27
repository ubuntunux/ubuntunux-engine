use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Innate physiology, temperament axes, and synaptic plasticity (`StoneAge @ 86d8e2d7`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentDna {
    pub metabolism_hunger_rate: f32,
    pub metabolism_fatigue_rate: f32,
    pub cold_sensitivity: f32,
    pub pain_tolerance: f32,
    pub natural_healing: f32,
    pub nurturing: f32,
    pub curiosity: f32,
    pub caution: f32,
    pub attachment: f32,
    pub autonomy: f32,
    pub resilience: f32,
    pub plasticity: f32,
}

impl Default for AgentDna {
    fn default() -> Self {
        Self {
            metabolism_hunger_rate: 1.0,
            metabolism_fatigue_rate: 1.0,
            cold_sensitivity: 0.5,
            pain_tolerance: 0.5,
            natural_healing: 0.5,
            nurturing: 0.5,
            curiosity: 0.5,
            caution: 0.5,
            attachment: 0.5,
            autonomy: 0.5,
            resilience: 0.5,
            plasticity: 0.4,
        }
    }
}

/// Optional `.data` profile override layer implementing inheritance (`merge_with_base`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentDnaPatch {
    pub base_profile: Option<String>,
    pub nurturing: Option<f32>,
    pub curiosity: Option<f32>,
    pub caution: Option<f32>,
    pub attachment: Option<f32>,
    pub autonomy: Option<f32>,
    pub resilience: Option<f32>,
    pub plasticity: Option<f32>,
}

impl AgentDna {
    pub fn merge_with_base(&self, patch: &AgentDnaPatch) -> Self {
        Self {
            nurturing: patch.nurturing.unwrap_or(self.nurturing).clamp(0.0, 1.0),
            curiosity: patch.curiosity.unwrap_or(self.curiosity).clamp(0.0, 1.0),
            caution: patch.caution.unwrap_or(self.caution).clamp(0.0, 1.0),
            attachment: patch.attachment.unwrap_or(self.attachment).clamp(0.0, 1.0),
            autonomy: patch.autonomy.unwrap_or(self.autonomy).clamp(0.0, 1.0),
            resilience: patch.resilience.unwrap_or(self.resilience).clamp(0.0, 1.0),
            plasticity: patch.plasticity.unwrap_or(self.plasticity).clamp(0.0, 1.0),
            ..*self
        }
    }
}
