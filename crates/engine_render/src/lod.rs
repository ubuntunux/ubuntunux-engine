//! Zero-Pop Seamless LOD pipeline (`Phase 3`, `ADR-010`):
//! - `SseLodSelector` (`±10%` hysteresis deadband)
//! - `StbnCrossfade` (deterministic `64×64×16` Spatio-Temporal Blue-Noise screen-door dither)
//! - `CdlodMorph` continuous terrain ring vertex morphing
//! - Octahedral hemisphere normal encoding/decoding for distant impostors

use serde::{Deserialize, Serialize};

/// Screen-Space Error LOD selector with `±10%` hysteresis deadband preventing boundary popping.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SseLodSelector {
    /// Pixel-error thresholds for switching to `LOD1`, `LOD2`, `LOD3` (descending).
    pub sse_thresholds_px: [f32; 3],
    pub hysteresis_ratio: f32,
}

impl Default for SseLodSelector {
    fn default() -> Self {
        Self {
            sse_thresholds_px: [12.0, 5.0, 2.0],
            hysteresis_ratio: 0.10,
        }
    }
}

impl SseLodSelector {
    pub fn compute_sse_px(
        geometric_error_m: f32,
        distance_m: f32,
        viewport_height_px: f32,
        fov_y_deg: f32,
    ) -> f32 {
        let half_fov = (fov_y_deg * 0.5).to_radians().tan().max(1e-4);
        let d = distance_m.max(0.05);
        (geometric_error_m * viewport_height_px) / (2.0 * d * half_fov)
    }

    /// Selects target LOD (`0..=3`) using `±hysteresis_ratio` around boundaries relative to `current_lod`.
    pub fn select_lod(&self, sse_px: f32, current_lod: u32) -> u32 {
        let h = self.hysteresis_ratio.clamp(0.0, 0.4);
        let mut lod = current_lod.min(3);

        // Downgrade (higher LOD index) requires SSE strictly below `(1 - h) * threshold`.
        while lod < 3 {
            let thresh = self.sse_thresholds_px[lod as usize] * (1.0 - h);
            if sse_px < thresh {
                lod += 1;
            } else {
                break;
            }
        }

        // Upgrade (lower LOD index) requires SSE strictly above `(1 + h) * threshold`.
        while lod > 0 {
            let thresh = self.sse_thresholds_px[(lod - 1) as usize] * (1.0 + h);
            if sse_px > thresh {
                lod -= 1;
            } else {
                break;
            }
        }
        lod
    }
}

/// Deterministic `64×64×16` Spatio-Temporal Blue-Noise screen-door dither crossfade (`0.25..0.4s`).
#[derive(Clone, Debug)]
pub struct StbnCrossfade {
    pub duration_sec: f32,
    table: Vec<u8>,
}

impl Default for StbnCrossfade {
    fn default() -> Self {
        Self::new(0.32)
    }
}

impl StbnCrossfade {
    pub const WIDTH: usize = 64;
    pub const HEIGHT: usize = 64;
    pub const SLICES: usize = 16;

    pub fn new(duration_sec: f32) -> Self {
        let mut table = Vec::with_capacity(Self::WIDTH * Self::HEIGHT * Self::SLICES);
        for z in 0..Self::SLICES {
            for y in 0..Self::HEIGHT {
                for x in 0..Self::WIDTH {
                    // R2 low-discrepancy sequence shifted by golden-ratio slice index for blue-noise spread.
                    let v = (0.5
                        + 0.754_877_66 * (x as f64)
                        + 0.569_840_29 * (y as f64)
                        + 0.618_033_98 * (z as f64))
                        .fract();
                    table.push((v * 255.0).round() as u8);
                }
            }
        }
        Self {
            duration_sec: duration_sec.clamp(0.15, 0.8),
            table,
        }
    }

    #[inline]
    pub fn sample(&self, px: u32, py: u32, frame_idx: u32) -> f32 {
        let x = (px as usize) % Self::WIDTH;
        let y = (py as usize) % Self::HEIGHT;
        let z = (frame_idx as usize) % Self::SLICES;
        let idx = (z * Self::HEIGHT + y) * Self::WIDTH + x;
        self.table[idx] as f32 / 255.0
    }

    /// Returns complementary `(keep_old, keep_new)` visibility for seamless LOD crossfade.
    pub fn dither_pair(&self, elapsed_sec: f32, px: u32, py: u32, frame_idx: u32) -> (bool, bool) {
        let t = (elapsed_sec / self.duration_sec).clamp(0.0, 1.0);
        if t <= 0.0 {
            return (true, false);
        }
        if t >= 1.0 {
            return (false, true);
        }
        let n = self.sample(px, py, frame_idx);
        let keep_new = n < t;
        (!keep_new, keep_new)
    }
}

/// `CDLOD` continuous terrain ring vertex morphing helper.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CdlodMorph {
    pub morph_start_m: f32,
    pub morph_end_m: f32,
}

impl CdlodMorph {
    #[inline]
    pub fn compute_morph_factor(self, distance_m: f32) -> f32 {
        let span = (self.morph_end_m - self.morph_start_m).max(1e-4);
        ((distance_m - self.morph_start_m) / span).clamp(0.0, 1.0)
    }
}

/// Unit-sphere octahedral normal encode to `[-1, 1]^2`.
#[inline]
pub fn octahedral_encode(n: [f32; 3]) -> [f32; 2] {
    let l1 = (n[0].abs() + n[1].abs() + n[2].abs()).max(1e-6);
    let mut x = n[0] / l1;
    let mut y = n[1] / l1;
    if n[2] < 0.0 {
        let ox = (1.0 - y.abs()) * if x >= 0.0 { 1.0 } else { -1.0 };
        let oy = (1.0 - x.abs()) * if y >= 0.0 { 1.0 } else { -1.0 };
        x = ox;
        y = oy;
    }
    [x, y]
}

/// Decodes an octahedral `[-1, 1]^2` coordinate back to a normalized 3D unit vector.
#[inline]
pub fn octahedral_decode(e: [f32; 2]) -> [f32; 3] {
    let mut x = e[0];
    let mut y = e[1];
    let z = 1.0 - x.abs() - y.abs();
    if z < 0.0 {
        let ox = (1.0 - y.abs()) * if x >= 0.0 { 1.0 } else { -1.0 };
        let oy = (1.0 - x.abs()) * if y >= 0.0 { 1.0 } else { -1.0 };
        x = ox;
        y = oy;
    }
    let len = (x * x + y * y + z * z).sqrt().max(1e-6);
    [x / len, y / len, z / len]
}
