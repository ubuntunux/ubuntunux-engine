//! Structural Similarity (SSIM) & PSNR image comparator for golden-frame regression (`Phase 3`).

use crate::rhi::RenderError;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SsimReport {
    pub width: u32,
    pub height: u32,
    pub ssim: f64,
    pub psnr_db: f64,
    pub mean_abs_diff: f64,
    pub max_abs_diff: u8,
}

#[inline]
fn rgba_luma(px: &[u8]) -> f64 {
    0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2])
}

/// Computes 8×8 windowed luminance SSIM, PSNR (dB), and RGB absolute deltas between two RGBA8 frames.
pub fn compute_rgba8_ssim(
    a: &[u8],
    b: &[u8],
    width: u32,
    height: u32,
) -> Result<SsimReport, RenderError> {
    let expected = (width as usize) * (height as usize) * 4;
    if a.len() != expected || b.len() != expected || width == 0 || height == 0 {
        return Err(RenderError::PngEncode(format!(
            "SSIM input mismatch: expected {expected} bytes for {width}x{height}, got {} and {}",
            a.len(),
            b.len()
        )));
    }

    let mut sum_abs = 0u64;
    let mut sum_sq = 0u64;
    let mut max_diff = 0u8;
    let channel_count = (width as usize) * (height as usize) * 3;
    for i in 0..((width as usize) * (height as usize)) {
        let base = i * 4;
        for c in 0..3 {
            let d = a[base + c].abs_diff(b[base + c]);
            sum_abs += u64::from(d);
            sum_sq += u64::from(d) * u64::from(d);
            max_diff = max_diff.max(d);
        }
    }
    let mean_abs_diff = sum_abs as f64 / channel_count.max(1) as f64;
    let mse = sum_sq as f64 / channel_count.max(1) as f64;
    let psnr_db = if mse <= 1e-12 {
        99.0
    } else {
        10.0 * ((255.0_f64 * 255.0_f64) / mse).log10()
    };

    const C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
    const C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
    let block = 8u32;
    let mut ssim_sum = 0.0_f64;
    let mut block_count = 0u64;

    let mut y0 = 0u32;
    while y0 < height {
        let y1 = (y0 + block).min(height);
        let mut x0 = 0u32;
        while x0 < width {
            let x1 = (x0 + block).min(width);
            let mut mx = 0.0_f64;
            let mut my = 0.0_f64;
            let mut count = 0.0_f64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let off = ((y * width + x) * 4) as usize;
                    mx += rgba_luma(&a[off..off + 4]);
                    my += rgba_luma(&b[off..off + 4]);
                    count += 1.0;
                }
            }
            mx /= count;
            my /= count;
            let mut vx = 0.0_f64;
            let mut vy = 0.0_f64;
            let mut cov = 0.0_f64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let off = ((y * width + x) * 4) as usize;
                    let dx = rgba_luma(&a[off..off + 4]) - mx;
                    let dy = rgba_luma(&b[off..off + 4]) - my;
                    vx += dx * dx;
                    vy += dy * dy;
                    cov += dx * dy;
                }
            }
            vx /= count;
            vy /= count;
            cov /= count;
            let num = (2.0 * mx * my + C1) * (2.0 * cov + C2);
            let den = (mx * mx + my * my + C1) * (vx + vy + C2);
            ssim_sum += num / den.max(1e-12);
            block_count += 1;
            x0 += block;
        }
        y0 += block;
    }

    Ok(SsimReport {
        width,
        height,
        ssim: (ssim_sum / block_count.max(1) as f64).clamp(-1.0, 1.0),
        psnr_db,
        mean_abs_diff,
        max_abs_diff: max_diff,
    })
}
