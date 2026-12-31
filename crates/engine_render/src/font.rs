//! Dynamic Korean/Latin TTF font atlas powered by pure-Rust `swash 0.2` (`Phase 5`).
//!
//! Zero `unsafe`, zero direct `std::fs` (caller passes raw font bytes).
//! Applies 4× supersampling, subtle dilation, and an S-curve alpha LUT for crisp Hangul strokes.

use crate::rhi::RenderError;
use std::collections::BTreeMap;
use swash::FontRef;
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;

/// System font auto-detection order matching Linux/Windows/macOS Korean TTF/TTC locations.
pub const KOREAN_FONT_CANDIDATE_PATHS: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
];

/// Smooth S-curve contrast LUT enhancing thin Korean stroke legibility after 4× downsampling.
pub fn s_curve_alpha_lut() -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let t = i as f32 / 255.0;
        let boosted = (t * 1.12).clamp(0.0, 1.0);
        let smooth = boosted * boosted * (3.0 - 2.0 * boosted);
        *slot = (smooth * 255.0).round() as u8;
    }
    lut
}

/// StoneAge perceptual alpha ramp (`gamma = 0.90`, `contrast = 0.45`).
pub fn stoneage_perceptual_alpha_lut(gamma: f32, contrast: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let t = (i as f32 / 255.0).clamp(0.0, 1.0);
        let g = t.powf(gamma.max(0.1));
        let c = ((g - 0.5) * (1.0 + contrast) + 0.5).clamp(0.0, 1.0);
        *slot = (c * 255.0).round() as u8;
    }
    lut
}

/// Metadata JSON emitted by `ubuntunux_asset_manager/tools/font/extract_font.py`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExtractedGlyphMeta {
    pub codepoint: u32,
    #[serde(default)]
    pub ch: String,
    pub uv_rect: [f32; 4],
    pub size_px: [u32; 2],
    pub bearing_px: [i32; 2],
    pub advance_px: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExtractedFontMeta {
    pub atlas_size: u32,
    pub pixel_size: f32,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub glyphs: Vec<ExtractedGlyphMeta>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphEntry {
    pub ch: char,
    pub uv_rect: [f32; 4],
    pub size_px: [u32; 2],
    pub bearing_px: [i32; 2],
    pub advance_px: f32,
}

/// Shelf-packed RGBA8 dynamic glyph atlas.
pub struct DynamicFontAtlas {
    font_bytes: Vec<u8>,
    font_index: usize,
    atlas_size: u32,
    pixel_size: f32,
    rgba: Vec<u8>,
    lut: [u8; 256],
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
    cache: BTreeMap<char, GlyphEntry>,
}

impl DynamicFontAtlas {
    pub fn from_font_bytes(
        font_bytes: Vec<u8>,
        font_index: usize,
        atlas_size: u32,
        pixel_size: f32,
    ) -> Result<Self, RenderError> {
        if FontRef::from_index(&font_bytes, font_index).is_none() {
            return Err(RenderError::TextureDecode {
                path: "dynamic_font_atlas".to_owned(),
                reason: "invalid TTF/OTF/TTC font bytes or font index".to_owned(),
            });
        }
        let size = atlas_size.clamp(64, 2048);
        Ok(Self {
            font_bytes,
            font_index,
            atlas_size: size,
            pixel_size: pixel_size.clamp(8.0, 96.0),
            rgba: vec![0u8; (size * size * 4) as usize],
            lut: stoneage_perceptual_alpha_lut(0.90, 0.45),
            cursor_x: 1,
            cursor_y: 1,
            row_height: 0,
            cache: BTreeMap::new(),
        })
    }

    /// Loads a pre-extracted `R8_UNORM` or `RGBA8_UNORM` font atlas + `.fontmeta.json`.
    pub fn from_extracted_atlas(
        meta_json: &[u8],
        tex: &crate::rhi::CpuTextureData,
    ) -> Result<Self, RenderError> {
        let meta: ExtractedFontMeta =
            serde_json::from_slice(meta_json).map_err(|e| RenderError::TextureDecode {
                path: "fontmeta.json".to_owned(),
                reason: e.to_string(),
            })?;
        let size = tex.width.max(1);
        let expected_px = (size * tex.height.max(1)) as usize;
        let mut rgba = vec![255u8; expected_px * 4];
        match tex.format {
            crate::rhi::TextureFormat::R8Unorm => {
                for (i, &a) in tex.bytes.iter().take(expected_px).enumerate() {
                    rgba[i * 4 + 3] = a;
                }
            }
            crate::rhi::TextureFormat::Rgba8Unorm | crate::rhi::TextureFormat::Rgba8Srgb => {
                let copy_len = tex.bytes.len().min(rgba.len());
                rgba[..copy_len].copy_from_slice(&tex.bytes[..copy_len]);
            }
            other => {
                return Err(RenderError::TextureDecode {
                    path: tex.name.clone(),
                    reason: format!("unsupported extracted font atlas format {other:?}"),
                });
            }
        }
        let mut cache = BTreeMap::new();
        for g in &meta.glyphs {
            if let Some(ch) = char::from_u32(g.codepoint) {
                cache.insert(
                    ch,
                    GlyphEntry {
                        ch,
                        uv_rect: g.uv_rect,
                        size_px: g.size_px,
                        bearing_px: g.bearing_px,
                        advance_px: g.advance_px,
                    },
                );
            }
        }
        Ok(Self {
            font_bytes: Vec::new(),
            font_index: 0,
            atlas_size: size,
            pixel_size: meta.pixel_size,
            rgba,
            lut: stoneage_perceptual_alpha_lut(0.90, 0.45),
            cursor_x: size,
            cursor_y: size,
            row_height: 0,
            cache,
        })
    }

    pub fn atlas_rgba8(&self) -> &[u8] {
        &self.rgba
    }

    pub fn atlas_size(&self) -> u32 {
        self.atlas_size
    }

    pub fn glyph_count(&self) -> usize {
        self.cache.len()
    }

    /// Rasterizes every unique char in `text` at 4× supersample scale, downsamples with
    /// dilation + S-curve alpha LUT, and shelf-packs into the RGBA8 atlas.
    pub fn rasterize_text(&mut self, text: &str) -> Vec<GlyphEntry> {
        let Some(font) = FontRef::from_index(&self.font_bytes, self.font_index) else {
            return text
                .chars()
                .filter_map(|ch| self.cache.get(&ch).copied())
                .collect();
        };
        let charmap = font.charmap();
        let metrics = font.metrics(&[]);
        let units_scale = if metrics.units_per_em > 0 {
            self.pixel_size / metrics.units_per_em as f32
        } else {
            1.0
        };
        let glyph_metrics = font.glyph_metrics(&[]);
        let mut ctx = ScaleContext::new();
        let mut scaler = ctx.builder(font).size(self.pixel_size * 4.0).build();
        let mut out = Vec::new();

        for ch in text.chars() {
            if let Some(&entry) = self.cache.get(&ch) {
                out.push(entry);
                continue;
            }
            let gid = charmap.map(ch);
            let advance_px = glyph_metrics.advance_width(gid) * units_scale;
            let image_opt = Render::new(&[Source::Outline])
                .format(Format::Alpha)
                .render(&mut scaler, gid);
            let Some(img) = image_opt else {
                let entry = GlyphEntry {
                    ch,
                    uv_rect: [0.0; 4],
                    size_px: [0, 0],
                    bearing_px: [0, 0],
                    advance_px,
                };
                self.cache.insert(ch, entry);
                out.push(entry);
                continue;
            };

            let sw = img.placement.width;
            let sh = img.placement.height;
            if sw == 0 || sh == 0 {
                let entry = GlyphEntry {
                    ch,
                    uv_rect: [0.0; 4],
                    size_px: [0, 0],
                    bearing_px: [0, 0],
                    advance_px,
                };
                self.cache.insert(ch, entry);
                out.push(entry);
                continue;
            }
            let dw = sw.div_ceil(4).max(1);
            let dh = sh.div_ceil(4).max(1);

            if self.cursor_x + dw + 1 >= self.atlas_size {
                self.cursor_x = 1;
                self.cursor_y += self.row_height + 2;
                self.row_height = 0;
            }
            if self.cursor_y + dh + 1 >= self.atlas_size {
                break;
            }

            // 4×4 box downsample + subtle dilation + S-curve alpha LUT.
            for dy in 0..dh {
                for dx in 0..dw {
                    let mut sum = 0u32;
                    let mut max_v = 0u8;
                    let mut count = 0u32;
                    for sy in (dy * 4)..((dy + 1) * 4).min(sh) {
                        for sx in (dx * 4)..((dx + 1) * 4).min(sw) {
                            let val = img.data[(sy * sw + sx) as usize];
                            sum += u32::from(val);
                            max_v = max_v.max(val);
                            count += 1;
                        }
                    }
                    let avg = if count > 0 { sum / count } else { 0 };
                    let dilated = ((avg * 3 + u32::from(max_v)) / 4).min(255) as usize;
                    let alpha = self.lut[dilated];
                    let ax = self.cursor_x + dx;
                    let ay = self.cursor_y + dy;
                    let off = ((ay * self.atlas_size + ax) * 4) as usize;
                    self.rgba[off] = 255;
                    self.rgba[off + 1] = 255;
                    self.rgba[off + 2] = 255;
                    self.rgba[off + 3] = alpha;
                }
            }

            let inv = 1.0 / self.atlas_size as f32;
            let entry = GlyphEntry {
                ch,
                uv_rect: [
                    self.cursor_x as f32 * inv,
                    self.cursor_y as f32 * inv,
                    dw as f32 * inv,
                    dh as f32 * inv,
                ],
                size_px: [dw, dh],
                bearing_px: [img.placement.left / 4, img.placement.top / 4],
                advance_px,
            };
            self.cursor_x += dw + 2;
            self.row_height = self.row_height.max(dh);
            self.cache.insert(ch, entry);
            out.push(entry);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swash_korean_and_latin_glyphs_rasterize_with_scurve_lut() {
        let Some(font_path) = KOREAN_FONT_CANDIDATE_PATHS
            .iter()
            .find(|p| std::path::Path::new(p).is_file())
        else {
            return;
        };
        let bytes = std::fs::read(font_path).expect("system font readable");
        let mut atlas = DynamicFontAtlas::from_font_bytes(bytes, 0, 512, 24.0)
            .expect("swash parses system font");
        let glyphs = atlas.rasterize_text("황금해머 분화구 호수 GoldenHammer");
        assert!(glyphs.len() >= 10);
        let non_empty = glyphs
            .iter()
            .filter(|g| g.size_px[0] > 0 && g.size_px[1] > 0)
            .count();
        assert!(non_empty >= 10, "expected rasterized Korean/Latin glyphs");
        let alpha_pixels = atlas
            .atlas_rgba8()
            .chunks_exact(4)
            .filter(|p| p[3] > 0)
            .count();
        assert!(alpha_pixels > 200, "expected visible glyph coverage");
        let space = glyphs.iter().find(|g| g.ch == ' ').expect("space glyph");
        assert_eq!(space.size_px, [0, 0]);
        assert!(space.advance_px > 0.0);
        let lut = s_curve_alpha_lut();
        assert_eq!(lut[0], 0);
        assert_eq!(lut[255], 255);
        let sa_lut = stoneage_perceptual_alpha_lut(0.90, 0.45);
        assert_eq!(sa_lut[0], 0);
        assert_eq!(sa_lut[255], 255);
        assert!(sa_lut[180] > 180);
    }

    #[test]
    fn loads_extracted_r8_font_atlas_and_meta() {
        let meta = br#"{
            "atlas_size": 4,
            "pixel_size": 16.0,
            "format": "R8_UNORM",
            "glyphs": [{
                "codepoint": 65,
                "ch": "A",
                "uv_rect": [0.0, 0.0, 0.5, 0.5],
                "size_px": [2, 2],
                "bearing_px": [0, 2],
                "advance_px": 10.0
            }]
        }"#;
        let tex = crate::rhi::CpuTextureData {
            name: "test_font.dds".to_owned(),
            width: 4,
            height: 4,
            format: crate::rhi::TextureFormat::R8Unorm,
            mips: vec![crate::rhi::MipSlice {
                level: 0,
                width: 4,
                height: 4,
                offset: 0,
                size: 16,
            }],
            bytes: vec![200u8; 16],
        };
        let mut atlas = DynamicFontAtlas::from_extracted_atlas(meta, &tex).expect("load atlas");
        assert_eq!(atlas.glyph_count(), 1);
        let g = atlas.rasterize_text("A");
        assert_eq!(g[0].ch, 'A');
        assert_eq!(atlas.atlas_rgba8()[3], 200);
    }
}
