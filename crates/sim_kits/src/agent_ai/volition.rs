use super::dna::AgentDna;
use super::synapse::{AffectDrive, AffectVector};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Explainable internal reason behind reluctance or refusal (`StoneAge @ 86d8e2d7`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VolitionReason {
    InDanger,
    Furious,
    UpsetOrDistant,
    Hungry,
    ExhaustedOrSleepy,
    ProtectiveWorry,
    Satiated,
    AbsorbedInActivity,
}

/// Voluntary NPC response outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VolitionOutcome {
    AcceptWarm,
    AcceptReluctant(VolitionReason),
    Refuse(VolitionReason),
}

impl VolitionOutcome {
    pub fn is_accepted(self) -> bool {
        !matches!(self, Self::Refuse(_))
    }

    pub fn is_refused(self) -> bool {
        matches!(self, Self::Refuse(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VolitionEvaluation {
    pub outcome: VolitionOutcome,
    pub compliance: f32,
    pub resistance: f32,
    pub margin: f32,
    pub dominant_reason: Option<VolitionReason>,
}

/// Tracks repeat-request pushback and refusal explanation context.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RecentRefusalState {
    pub option_tag: u8,
    pub reason: Option<VolitionReason>,
    pub repeat_count: u8,
    pub remaining_sec: f32,
}

impl RecentRefusalState {
    pub fn tick(&mut self, dt_sec: f32) {
        if self.remaining_sec > 0.0 {
            self.remaining_sec = (self.remaining_sec - dt_sec.max(0.0)).max(0.0);
            if self.remaining_sec == 0.0 {
                *self = Self::default();
            }
        }
    }

    pub fn record_refusal(&mut self, option_tag: u8, reason: VolitionReason) {
        if self.remaining_sec > 0.0 && self.option_tag == option_tag && self.reason.is_some() {
            self.repeat_count = self.repeat_count.saturating_add(1);
        } else {
            self.repeat_count = 1;
        }
        self.option_tag = option_tag;
        self.reason = Some(reason);
        self.remaining_sec = 45.0;
    }

    pub fn repeat_count_for(&self, option_tag: u8) -> u8 {
        if self.remaining_sec > 0.0 && self.option_tag == option_tag {
            self.repeat_count
        } else {
            0
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct VolitionRequest {
    pub option_tag: u8,
    pub affects: AffectVector,
    pub dna: AgentDna,
    pub bond: f32,
    pub trust: f32,
    pub fatigue: f32,
    pub in_danger: bool,
    pub upset: f32,
}

/// Evaluates whether an NPC warmly complies, reluctantly yields, or refuses with explanation.
pub struct VolitionEvaluator;

impl VolitionEvaluator {
    pub fn evaluate(req: &VolitionRequest, recent: &mut RecentRefusalState) -> VolitionEvaluation {
        let compliance = req.bond * 0.45
            + req.trust * 0.35
            + req.dna.attachment * 0.25
            + req.affects.get(AffectDrive::Bond) * 0.25;

        let repeats = f32::from(recent.repeat_count_for(req.option_tag));
        let mut resistance =
            req.dna.autonomy * 0.35 + req.upset * 0.5 + req.fatigue * 0.4 + repeats * 0.16;
        let mut dominant = if req.in_danger {
            resistance += 0.75;
            Some(VolitionReason::InDanger)
        } else if req.upset > 0.65 {
            Some(VolitionReason::UpsetOrDistant)
        } else if req.fatigue > 0.72 {
            Some(VolitionReason::ExhaustedOrSleepy)
        } else if repeats >= 1.0 {
            Some(VolitionReason::AbsorbedInActivity)
        } else {
            None
        };

        let margin = compliance - resistance;
        let outcome = if margin >= 0.15 && !req.in_danger {
            VolitionOutcome::AcceptWarm
        } else if margin >= -0.25 && !req.in_danger {
            let reason = dominant.unwrap_or(VolitionReason::AbsorbedInActivity);
            dominant = Some(reason);
            VolitionOutcome::AcceptReluctant(reason)
        } else {
            let reason = dominant.unwrap_or(VolitionReason::UpsetOrDistant);
            dominant = Some(reason);
            recent.record_refusal(req.option_tag, reason);
            VolitionOutcome::Refuse(reason)
        };

        VolitionEvaluation {
            outcome,
            compliance,
            resistance,
            margin,
            dominant_reason: dominant,
        }
    }
}
