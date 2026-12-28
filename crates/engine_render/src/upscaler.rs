//! `RenderUpscaler` plugin boundary & `TAAU + RCAS` native temporal upscaler (`Phase 7-E`).
//!
//! Defines the engine-side boundary for external `FSR 2/3`, `XeSS`, or `DLSS` adapters
//! while providing deterministic Halton (2, 3) sub-pixel jitter and `TaauRcasUpscaler`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpscalerBackendKind {
    NativeTaauRcas,
    Fsr23Adapter,
    XessAdapter,
    DlssAdapter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UpscalerFrameInputs {
    pub internal_width: u32,
    pub internal_height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub jitter_ndc: [f32; 2],
    pub history_weight: f32,
    pub rcas_sharpness: f32,
    pub reset_history: bool,
}

/// Pluggable temporal upscaling contract (`NativeTaauRcas`, `FSR 2/3`, `XeSS`, `DLSS`).
pub trait RenderUpscaler: Send + Sync {
    fn backend_kind(&self) -> UpscalerBackendKind;
    fn name(&self) -> &'static str;
    fn supports_hdr_input(&self) -> bool {
        true
    }
    fn recommended_jitter(&self, frame_index: u32, internal_w: u32, internal_h: u32) -> [f32; 2] {
        halton_2_3_jitter_ndc(frame_index, internal_w, internal_h)
    }
    fn prepare_frame(&mut self, inputs: &UpscalerFrameInputs);
}

/// Deterministic Halton (2, 3) sequence mapped to NDC jitter offset `[-0.5, +0.5] px`.
pub fn halton_2_3_jitter_ndc(frame_index: u32, width: u32, height: u32) -> [f32; 2] {
    let idx = (frame_index % 16) + 1;
    let hx = radical_inverse(idx, 2) - 0.5;
    let hy = radical_inverse(idx, 3) - 0.5;
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    [(hx * 2.0) / w, (hy * 2.0) / h]
}

fn radical_inverse(mut index: u32, base: u32) -> f32 {
    let mut f = 1.0_f32;
    let mut r = 0.0_f32;
    let b = base as f32;
    while index > 0 {
        f /= b;
        r += f * (index % base) as f32;
        index /= base;
    }
    r
}

/// Default built-in `TAAU + HDR-Safe AMD RCAS` temporal upscaler implementation.
#[derive(Clone, Debug, Default)]
pub struct TaauRcasUpscaler {
    pub last_inputs: Option<UpscalerFrameInputs>,
    pub frames_prepared: u64,
}

impl RenderUpscaler for TaauRcasUpscaler {
    fn backend_kind(&self) -> UpscalerBackendKind {
        UpscalerBackendKind::NativeTaauRcas
    }
    fn name(&self) -> &'static str {
        "native_taau_rcas"
    }
    fn prepare_frame(&mut self, inputs: &UpscalerFrameInputs) {
        self.last_inputs = Some(*inputs);
        self.frames_prepared = self.frames_prepared.saturating_add(1);
    }
}
