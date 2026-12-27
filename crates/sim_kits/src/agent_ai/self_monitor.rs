use super::synapse::{AffectDrive, NeuralMemoryGraph};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Internal physiological/emotional reading taken before and after an action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InteroceptiveSnapshot {
    pub hp_ratio: f32,
    pub fatigue: f32,
    pub distress: f32,
    pub warmth: f32,
}

/// Efference-copy episode trace measuring actual vs expected relief (`StoneAge @ 86d8e2d7`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActionEpisodeTrace {
    pub action: String,
    pub drive: AffectDrive,
    pub before: InteroceptiveSnapshot,
    pub expected_relief: f32,
}

/// Self-monitoring feedback loop adjusting neural weights when outcomes beat or disappoint expectations.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SelfMonitor {
    pub active_trace: Option<ActionEpisodeTrace>,
    pub episodes_evaluated: u64,
    pub cumulative_prediction_error: f32,
}

impl SelfMonitor {
    pub fn begin_episode(
        &mut self,
        action: impl Into<String>,
        drive: AffectDrive,
        before: InteroceptiveSnapshot,
        expected_relief: f32,
    ) {
        self.active_trace = Some(ActionEpisodeTrace {
            action: action.into(),
            drive,
            before,
            expected_relief: expected_relief.clamp(0.0, 1.0),
        });
    }

    /// Evaluates the active episode against actual post-action state and tunes `graph`.
    pub fn finish_episode(
        &mut self,
        after: InteroceptiveSnapshot,
        plasticity: f32,
        graph: &mut NeuralMemoryGraph,
    ) -> Option<f32> {
        let trace = self.active_trace.take()?;
        let actual_relief = (trace.before.distress - after.distress)
            + (after.hp_ratio - trace.before.hp_ratio) * 0.5
            + (trace.before.fatigue - after.fatigue) * 0.4;
        let prediction_error = actual_relief - trace.expected_relief;
        self.episodes_evaluated += 1;
        self.cumulative_prediction_error += prediction_error;

        let delta = (prediction_error * plasticity.clamp(0.05, 1.0) * 0.35).clamp(-0.3, 0.3);
        graph.reinforce_action(trace.drive, trace.action, delta, false);
        Some(prediction_error)
    }
}
