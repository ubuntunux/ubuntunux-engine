/// Fixed-timestep frame accumulator matching `RustEngine3D/src/core/engine_core.rs`.
#[derive(Clone, Debug)]
pub struct FixedTimestepClock {
    fixed_dt_sec: f64,
    max_fixed_steps_per_frame: u32,
    accumulator_sec: f64,
    alpha: f32,
    elapsed_fixed_steps: u64,
}

impl Default for FixedTimestepClock {
    fn default() -> Self {
        Self::new(1.0 / 60.0, 5)
    }
}

impl FixedTimestepClock {
    pub fn new(fixed_dt_sec: f64, max_fixed_steps_per_frame: u32) -> Self {
        Self {
            fixed_dt_sec: fixed_dt_sec.max(1e-4),
            max_fixed_steps_per_frame: max_fixed_steps_per_frame.max(1),
            accumulator_sec: 0.0,
            alpha: 0.0,
            elapsed_fixed_steps: 0,
        }
    }

    pub fn fixed_dt_sec(&self) -> f64 {
        self.fixed_dt_sec
    }

    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    pub fn elapsed_fixed_steps(&self) -> u64 {
        self.elapsed_fixed_steps
    }

    pub fn reset(&mut self) {
        self.accumulator_sec = 0.0;
        self.alpha = 0.0;
    }

    /// Accumulates real frame delta and returns how many fixed ticks should run.
    /// Caps spiral-of-death hitches to `max_fixed_steps_per_frame`.
    pub fn accumulate(&mut self, delta_sec: f64) -> u32 {
        if delta_sec.is_finite() && delta_sec > 0.0 {
            self.accumulator_sec += delta_sec;
        }
        let mut steps = 0u32;
        while self.accumulator_sec >= self.fixed_dt_sec && steps < self.max_fixed_steps_per_frame {
            self.accumulator_sec -= self.fixed_dt_sec;
            steps += 1;
            self.elapsed_fixed_steps += 1;
        }
        if steps == self.max_fixed_steps_per_frame && self.accumulator_sec >= self.fixed_dt_sec {
            self.accumulator_sec = self.accumulator_sec.rem_euclid(self.fixed_dt_sec);
        }
        self.alpha = (self.accumulator_sec / self.fixed_dt_sec).clamp(0.0, 1.0) as f32;
        steps
    }
}

/// Monotonic wall-clock timestamp helper scoped to Layer 2 runtime loops.
#[allow(clippy::disallowed_methods)]
pub fn monotonic_now() -> std::time::Instant {
    std::time::Instant::now()
}
