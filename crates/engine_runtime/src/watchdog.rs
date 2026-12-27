//! Real-input playtest & streaming stress watchdog (`Phase 5`, `ADR-010` / `ADR-011`).

use core_schema::Diagnostic;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WatchdogThresholds {
    pub min_floor_y: f32,
    pub max_transfer_stall_ms: f64,
    pub allow_vvl_errors: bool,
    pub allow_ram_backpressure_violations: bool,
}

impl Default for WatchdogThresholds {
    fn default() -> Self {
        Self {
            min_floor_y: -5.0,
            max_transfer_stall_ms: 0.5,
            allow_vvl_errors: false,
            allow_ram_backpressure_violations: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WatchdogFrameSample {
    pub tick: u64,
    pub actor_positions: Vec<[f32; 3]>,
    pub vvl_errors: u32,
    pub vvl_warnings: u32,
    pub transfer_stall_ms: f64,
    pub ram_backpressure_violations: u32,
    pub floor_fall_count: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WatchdogReport {
    pub passed: bool,
    pub frames_checked: usize,
    pub total_vvl_errors: u32,
    pub total_vvl_warnings: u32,
    pub max_transfer_stall_ms: f64,
    pub total_ram_backpressure_violations: u32,
    pub total_floor_falls: u32,
    pub violations: Vec<Diagnostic>,
}

/// Evaluates frame samples against invariant thresholds for crashes, NaNs, falls, stalls & VVL.
#[derive(Clone, Debug)]
pub struct PlaytestWatchdog {
    thresholds: WatchdogThresholds,
    frames_checked: usize,
    total_vvl_errors: u32,
    total_vvl_warnings: u32,
    max_transfer_stall_ms: f64,
    total_ram_violations: u32,
    total_floor_falls: u32,
    violations: Vec<Diagnostic>,
}

impl PlaytestWatchdog {
    pub fn new(thresholds: WatchdogThresholds) -> Self {
        Self {
            thresholds,
            frames_checked: 0,
            total_vvl_errors: 0,
            total_vvl_warnings: 0,
            max_transfer_stall_ms: 0.0,
            total_ram_violations: 0,
            total_floor_falls: 0,
            violations: Vec::new(),
        }
    }

    pub fn observe(&mut self, sample: &WatchdogFrameSample) {
        self.frames_checked += 1;
        self.total_vvl_errors += sample.vvl_errors;
        self.total_vvl_warnings += sample.vvl_warnings;
        self.max_transfer_stall_ms = self.max_transfer_stall_ms.max(sample.transfer_stall_ms);
        self.total_ram_violations += sample.ram_backpressure_violations;
        self.total_floor_falls += sample.floor_fall_count;

        for (i, pos) in sample.actor_positions.iter().enumerate() {
            if !pos[0].is_finite() || !pos[1].is_finite() || !pos[2].is_finite() {
                self.violations.push(Diagnostic::error(
                    "WATCHDOG_NAN_POSITION",
                    format!("tick:{}/actor:{i}", sample.tick),
                    format!("non-finite actor position: {pos:?}"),
                    "Check physics/motor velocity normalization and delta-time clamps.",
                ));
            } else if pos[1] < self.thresholds.min_floor_y {
                self.total_floor_falls += 1;
                self.violations.push(Diagnostic::error(
                    "WATCHDOG_FLOOR_FALL",
                    format!("tick:{}/actor:{i}", sample.tick),
                    format!(
                        "actor fell below floor y={} < {}",
                        pos[1], self.thresholds.min_floor_y
                    ),
                    "Enable WorldCellStreamer floor safety lock.",
                ));
            }
        }
        if sample.vvl_errors > 0 && !self.thresholds.allow_vvl_errors {
            self.violations.push(Diagnostic::error(
                "WATCHDOG_VVL_ERROR",
                format!("tick:{}", sample.tick),
                format!("{} Vulkan validation error(s) detected", sample.vvl_errors),
                "Inspect Synchronization2 barriers and image layouts.",
            ));
        }
        if sample.transfer_stall_ms > self.thresholds.max_transfer_stall_ms {
            self.violations.push(Diagnostic::error(
                "WATCHDOG_TRANSFER_STALL",
                format!("tick:{}", sample.tick),
                format!(
                    "transfer stall {:.3} ms exceeded {:.3} ms",
                    sample.transfer_stall_ms, self.thresholds.max_transfer_stall_ms
                ),
                "Move uploads off the render thread onto the dedicated transfer queue.",
            ));
        }
        if sample.ram_backpressure_violations > 0
            && !self.thresholds.allow_ram_backpressure_violations
        {
            self.violations.push(Diagnostic::error(
                "WATCHDOG_RAM_BACKPRESSURE",
                format!("tick:{}", sample.tick),
                format!(
                    "{} RAM backpressure violation(s)",
                    sample.ram_backpressure_violations
                ),
                "Cap L2 decode pool queue depth.",
            ));
        }
    }

    pub fn report(&self) -> WatchdogReport {
        WatchdogReport {
            passed: self.violations.is_empty(),
            frames_checked: self.frames_checked,
            total_vvl_errors: self.total_vvl_errors,
            total_vvl_warnings: self.total_vvl_warnings,
            max_transfer_stall_ms: self.max_transfer_stall_ms,
            total_ram_backpressure_violations: self.total_ram_violations,
            total_floor_falls: self.total_floor_falls,
            violations: self.violations.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_passes_clean_run_and_flags_violations() {
        let mut clean = PlaytestWatchdog::new(WatchdogThresholds::default());
        clean.observe(&WatchdogFrameSample {
            tick: 1,
            actor_positions: vec![[0.0, 0.0, 0.0]],
            vvl_errors: 0,
            vvl_warnings: 0,
            transfer_stall_ms: 0.0,
            ram_backpressure_violations: 0,
            floor_fall_count: 0,
        });
        assert!(clean.report().passed);

        let mut bad = PlaytestWatchdog::new(WatchdogThresholds::default());
        bad.observe(&WatchdogFrameSample {
            tick: 2,
            actor_positions: vec![[f32::NAN, 0.0, 0.0], [0.0, -12.0, 0.0]],
            vvl_errors: 1,
            vvl_warnings: 0,
            transfer_stall_ms: 4.0,
            ram_backpressure_violations: 1,
            floor_fall_count: 0,
        });
        let rep = bad.report();
        assert!(!rep.passed);
        assert!(rep.violations.len() >= 4);
    }
}
