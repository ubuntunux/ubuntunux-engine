//! Auto-Exposure, Dual Tonemapper (`AgX Punchy` / `ACES Filmic`), `32³` 3D Color Grading LUT,
//! `Stylized Ink Outline`, and `16-Bit Retro` `RenderFeature` definitions (`Phase 7-E`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TonemapOperator {
    AgxPunchy,
    AcesFilmic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ColorGradeLutPreset {
    Neutral,
    WarmCinematic,
    CoolNoir,
    Vibrant,
    WarmGolden,
    CoolCrisp,
    Filmic,
    Pastel,
}

impl ColorGradeLutPreset {
    pub const ALL: [Self; 8] = [
        Self::Neutral,
        Self::Vibrant,
        Self::WarmGolden,
        Self::CoolCrisp,
        Self::Filmic,
        Self::Pastel,
        Self::WarmCinematic,
        Self::CoolNoir,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Neutral => "Off / Neutral",
            Self::Vibrant => "Stylized Vibrant",
            Self::WarmGolden => "Warm Golden",
            Self::CoolCrisp => "Cool Crisp",
            Self::Filmic => "Filmic",
            Self::Pastel => "Soft Pastel",
            Self::WarmCinematic => "Warm Cinematic",
            Self::CoolNoir => "Cool Noir",
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&v| v == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn from_cli_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "neutral" | "none" | "off" => Some(Self::Neutral),
            "vibrant" => Some(Self::Vibrant),
            "warm_golden" | "golden" => Some(Self::WarmGolden),
            "cool_crisp" | "cool" => Some(Self::CoolCrisp),
            "filmic" => Some(Self::Filmic),
            "pastel" => Some(Self::Pastel),
            "warm_cinematic" => Some(Self::WarmCinematic),
            "cool_noir" => Some(Self::CoolNoir),
            _ => None,
        }
    }
}

/// Generates a `32³` `RGBA16F` 3D color-grading LUT for the given cinematic preset.
pub fn build_color_grade_lut32_rgba16f(preset: ColorGradeLutPreset) -> Vec<u16> {
    let n = 32usize;
    let mut out = Vec::with_capacity(n * n * n * 4);
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let mut rf = r as f32 / (n - 1) as f32;
                let mut gf = g as f32 / (n - 1) as f32;
                let mut bf = b as f32 / (n - 1) as f32;
                match preset {
                    ColorGradeLutPreset::Neutral => {}
                    ColorGradeLutPreset::WarmCinematic => {
                        rf = (rf * 1.12).min(1.0).powf(1.18);
                        gf = (gf * 0.90).min(1.0).powf(1.42);
                        bf = (bf * 0.56).min(1.0).powf(1.75);
                    }
                    ColorGradeLutPreset::CoolNoir => {
                        let luma = rf * 0.2126 + gf * 0.7152 + bf * 0.0722;
                        rf = luma * 0.55 + rf * 0.35;
                        gf = luma * 0.55 + gf * 0.42;
                        bf = (luma * 0.55 + bf * 0.58 + 0.06).min(1.0);
                    }
                    ColorGradeLutPreset::Vibrant => {
                        let luma = rf * 0.2126 + gf * 0.7152 + bf * 0.0722;
                        rf = (luma + (rf - luma) * 1.24).clamp(0.0, 1.0);
                        gf = (luma + (gf - luma) * 1.20).clamp(0.0, 1.0);
                        bf = (luma + (bf - luma) * 1.22).clamp(0.0, 1.0);
                    }
                    ColorGradeLutPreset::WarmGolden => {
                        rf = (rf * 1.08 + 0.02).clamp(0.0, 1.0).powf(0.96);
                        gf = (gf * 1.01 + 0.01).clamp(0.0, 1.0).powf(1.02);
                        bf = (bf * 0.88).clamp(0.0, 1.0).powf(1.12);
                    }
                    ColorGradeLutPreset::CoolCrisp => {
                        rf = (rf * 0.94).clamp(0.0, 1.0).powf(1.04);
                        gf = (gf * 1.02).clamp(0.0, 1.0);
                        bf = (bf * 1.10 + 0.02).clamp(0.0, 1.0).powf(0.96);
                    }
                    ColorGradeLutPreset::Filmic => {
                        let scurve = |x: f32| x * x * (3.0 - 2.0 * x);
                        rf = (rf * 0.65 + scurve(rf) * 0.35) * 0.96 + 0.02;
                        gf = (gf * 0.65 + scurve(gf) * 0.35) * 0.95 + 0.02;
                        bf = (bf * 0.65 + scurve(bf) * 0.35) * 0.92 + 0.04;
                    }
                    ColorGradeLutPreset::Pastel => {
                        let luma = rf * 0.2126 + gf * 0.7152 + bf * 0.0722;
                        rf = (luma * 0.22 + rf * 0.78) * 0.88 + 0.08;
                        gf = (luma * 0.22 + gf * 0.78) * 0.88 + 0.08;
                        bf = (luma * 0.22 + bf * 0.78) * 0.88 + 0.09;
                    }
                }
                out.push(f32_to_f16(rf.clamp(0.0, 1.0)));
                out.push(f32_to_f16(gf.clamp(0.0, 1.0)));
                out.push(f32_to_f16(bf.clamp(0.0, 1.0)));
                out.push(f32_to_f16(1.0));
            }
        }
    }
    out
}

fn f32_to_f16(val: f32) -> u16 {
    let bits = val.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mant = bits & 0x007f_ffff;
    if exp <= 0 {
        sign
    } else if exp >= 31 {
        sign | 0x7c00
    } else {
        sign | ((exp as u16) << 10) | ((mant >> 13) as u16)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TonemapGradeConfig {
    pub operator: TonemapOperator,
    pub use_auto_exposure: bool,
    pub manual_exposure: f32,
    pub lut_preset: ColorGradeLutPreset,
    pub lut_strength: f32,
    pub vignette_strength: f32,
}

impl Default for TonemapGradeConfig {
    fn default() -> Self {
        Self {
            operator: TonemapOperator::AgxPunchy,
            use_auto_exposure: false,
            manual_exposure: 1.05,
            lut_preset: ColorGradeLutPreset::Neutral,
            lut_strength: 0.0,
            vignette_strength: 0.28,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TonemapGradeFeature {
    pub width: u32,
    pub height: u32,
    pub config: TonemapGradeConfig,
}

impl RenderFeature for TonemapGradeFeature {
    fn id(&self) -> &'static str {
        "tonemap_grade_lut32"
    }
    fn enabled(&self) -> bool {
        true
    }
    fn set_enabled(&mut self, _enabled: bool) {}
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let ldr = graph.get_or_create_resource(
            "ldr_color_out",
            RgResourceKind::StorageImage,
            self.width.max(1),
            self.height.max(1),
            false,
        );
        builder.write(ldr, RgUsage::WriteStorage);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StylizedOutlineConfig {
    pub enabled: bool,
    pub depth_threshold: f32,
    pub normal_threshold: f32,
    pub ink_strength: f32,
}

impl Default for StylizedOutlineConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            depth_threshold: 0.015,
            normal_threshold: 0.45,
            ink_strength: 0.92,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct StylizedOutlineFeature {
    pub width: u32,
    pub height: u32,
    pub config: StylizedOutlineConfig,
}

impl RenderFeature for StylizedOutlineFeature {
    fn id(&self) -> &'static str {
        "stylized_ink_outline"
    }
    fn enabled(&self) -> bool {
        self.config.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.config.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let ldr = graph.get_or_create_resource(
            "ldr_outline_out",
            RgResourceKind::StorageImage,
            self.width.max(1),
            self.height.max(1),
            false,
        );
        builder.write(ldr, RgUsage::WriteStorage);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Retro16BitConfig {
    pub enabled: bool,
    pub pixel_scale: f32,
    pub dither_strength: f32,
}

impl Default for Retro16BitConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            pixel_scale: 4.0,
            dither_strength: 1.0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Retro16BitFeature {
    pub width: u32,
    pub height: u32,
    pub config: Retro16BitConfig,
}

impl RenderFeature for Retro16BitFeature {
    fn id(&self) -> &'static str {
        "retro_16bit_pixel_art"
    }
    fn enabled(&self) -> bool {
        self.config.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.config.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let ldr = graph.get_or_create_resource(
            "ldr_retro_out",
            RgResourceKind::StorageImage,
            self.width.max(1),
            self.height.max(1),
            false,
        );
        builder.write(ldr, RgUsage::WriteStorage);
    }
}
