//! `3×4` `TemporalFilmstrip` contact-sheet compositor, debug AOV overlays, and built-in
//! 5×7 bitmap HUD stamp (`Phase 1-C`, `ADR-011`).

use crate::rhi::RenderError;
use core_schema::{AovDebugMode, FilmstripTileMeta, ScreenSpaceEntityBbox};

/// One captured frame tile fed into [`compose_filmstrip_grid`].
#[derive(Clone, Debug)]
pub struct FilmstripTileInput {
    pub tick: u64,
    pub input_label: String,
    pub speed_mps: f32,
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub bboxes: Vec<ScreenSpaceEntityBbox>,
}

/// Deterministic high-contrast entity color derived from `EntityId::index`.
fn entity_mask_color(index: u32) -> [u8; 3] {
    const PALETTE: [[u8; 3]; 8] = [
        [242, 184, 52],
        [224, 68, 62],
        [66, 198, 128],
        [72, 148, 240],
        [198, 92, 232],
        [245, 134, 48],
        [64, 212, 212],
        [220, 224, 96],
    ];
    PALETTE[(index as usize) % PALETTE.len()]
}

/// Applies an optional debug AOV overlay (`Depth`, `EntityIdMask`, or `WireframeBbox`) in place.
pub fn apply_debug_aov(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    bboxes: &[ScreenSpaceEntityBbox],
    mode: AovDebugMode,
) {
    match mode {
        AovDebugMode::Lit => {}
        AovDebugMode::Depth => {
            for px in rgba.chunks_exact_mut(4) {
                let luma = (0.299 * f32::from(px[0])
                    + 0.587 * f32::from(px[1])
                    + 0.114 * f32::from(px[2]))
                    / 255.0;
                let v = (luma * 0.35 * 255.0) as u8;
                px[0] = v;
                px[1] = v;
                px[2] = v.saturating_add(16);
            }
            for b in bboxes.iter().filter(|b| b.visible) {
                let d = ((b.min_depth + b.max_depth) * 0.5).clamp(0.0, 1.0);
                let col = [
                    (d * 255.0) as u8,
                    ((1.0 - (d - 0.5).abs() * 2.0) * 200.0) as u8,
                    ((1.0 - d) * 255.0) as u8,
                ];
                blend_rect(rgba, width, height, b, col, 0.38);
                draw_rect_border(rgba, width, height, b, col, 2);
            }
        }
        AovDebugMode::EntityIdMask => {
            for px in rgba.chunks_exact_mut(4) {
                px[0] /= 3;
                px[1] /= 3;
                px[2] /= 3;
            }
            for b in bboxes.iter().filter(|b| b.visible) {
                let col = entity_mask_color(b.entity.index);
                blend_rect(rgba, width, height, b, col, 0.45);
                draw_rect_border(rgba, width, height, b, col, 2);
            }
        }
        AovDebugMode::WireframeBbox => {
            for b in bboxes.iter().filter(|b| b.visible) {
                let col = entity_mask_color(b.entity.index);
                draw_rect_border(rgba, width, height, b, col, 2);
            }
        }
    }
}

fn blend_rect(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    bbox: &ScreenSpaceEntityBbox,
    color: [u8; 3],
    alpha: f32,
) {
    let x0 = (bbox.x.max(0.0) as u32).min(w);
    let y0 = (bbox.y.max(0.0) as u32).min(h);
    let x1 = ((bbox.x + bbox.width).max(0.0) as u32).min(w);
    let y1 = ((bbox.y + bbox.height).max(0.0) as u32).min(h);
    let inv = 1.0 - alpha;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y * w + x) * 4) as usize;
            if idx + 3 < rgba.len() {
                rgba[idx] = (f32::from(rgba[idx]) * inv + f32::from(color[0]) * alpha) as u8;
                rgba[idx + 1] =
                    (f32::from(rgba[idx + 1]) * inv + f32::from(color[1]) * alpha) as u8;
                rgba[idx + 2] =
                    (f32::from(rgba[idx + 2]) * inv + f32::from(color[2]) * alpha) as u8;
            }
        }
    }
}

fn draw_rect_border(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    bbox: &ScreenSpaceEntityBbox,
    color: [u8; 3],
    thickness: u32,
) {
    let x0 = (bbox.x.max(0.0) as u32).min(w.saturating_sub(1));
    let y0 = (bbox.y.max(0.0) as u32).min(h.saturating_sub(1));
    let x1 = ((bbox.x + bbox.width).max(0.0) as u32).min(w.saturating_sub(1));
    let y1 = ((bbox.y + bbox.height).max(0.0) as u32).min(h.saturating_sub(1));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let set_px = |buf: &mut [u8], x: u32, y: u32| {
        if x < w && y < h {
            let idx = ((y * w + x) * 4) as usize;
            buf[idx] = color[0];
            buf[idx + 1] = color[1];
            buf[idx + 2] = color[2];
            buf[idx + 3] = 255;
        }
    };
    for t in 0..thickness {
        for x in x0..=x1 {
            set_px(rgba, x, y0.saturating_add(t));
            set_px(rgba, x, y1.saturating_sub(t));
        }
        for y in y0..=y1 {
            set_px(rgba, x0.saturating_add(t), y);
            set_px(rgba, x1.saturating_sub(t), y);
        }
    }
}

/// Composites up to `cols * rows` frame tiles into a single RGBA8 contact-sheet image
/// with border dividers, AOV overlays, and stamped HUD text (`T:<tick> V:<speed> <input>`).
pub fn compose_filmstrip_grid(
    tiles: &[FilmstripTileInput],
    cols: u32,
    rows: u32,
    aov: AovDebugMode,
) -> Result<(Vec<u8>, u32, u32, Vec<FilmstripTileMeta>), RenderError> {
    if tiles.is_empty() || cols == 0 || rows == 0 {
        return Err(RenderError::PngEncode(
            "filmstrip requires at least 1 tile and nonzero cols/rows".to_owned(),
        ));
    }
    let tw = tiles[0].width.max(1);
    let th = tiles[0].height.max(1);
    let pad = 2u32;
    let sheet_w = cols * tw + (cols + 1) * pad;
    let sheet_h = rows * th + (rows + 1) * pad;
    let mut sheet = vec![24u8; (sheet_w * sheet_h * 4) as usize];
    for px in sheet.chunks_exact_mut(4) {
        px[0] = 20;
        px[1] = 22;
        px[2] = 28;
        px[3] = 255;
    }

    let max_tiles = (cols * rows) as usize;
    let mut meta = Vec::with_capacity(tiles.len().min(max_tiles));

    for (idx, tile) in tiles.iter().take(max_tiles).enumerate() {
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        let ox = pad + col * (tw + pad);
        let oy = pad + row * (th + pad);

        let mut buf = tile.rgba.clone();
        if buf.len() != (tw * th * 4) as usize {
            return Err(RenderError::PngEncode(format!(
                "tile {idx} RGBA buffer size mismatch"
            )));
        }
        apply_debug_aov(&mut buf, tw, th, &tile.bboxes, aov);

        // Stamp dark HUD bar + crisp ASCII label at top of tile.
        let bar_h = 14u32.min(th);
        for y in 0..bar_h {
            for x in 0..tw {
                let p = ((y * tw + x) * 4) as usize;
                buf[p] /= 3;
                buf[p + 1] /= 3;
                buf[p + 2] /= 3;
            }
        }
        let stamp = format!(
            "T:{} V:{:.1} {}",
            tile.tick, tile.speed_mps, tile.input_label
        );
        draw_text_5x7(&mut buf, tw, th, 4, 3, &stamp, [245, 224, 140]);

        for y in 0..th {
            let src_start = (y * tw * 4) as usize;
            let dst_start = (((oy + y) * sheet_w + ox) * 4) as usize;
            let row_bytes = (tw * 4) as usize;
            sheet[dst_start..dst_start + row_bytes]
                .copy_from_slice(&buf[src_start..src_start + row_bytes]);
        }

        meta.push(FilmstripTileMeta {
            tile_index: idx as u32,
            row,
            col,
            tick: tile.tick,
            input_label: tile.input_label.clone(),
            speed_mps: tile.speed_mps,
            entity_bboxes: tile.bboxes.clone(),
        });
    }

    Ok((sheet, sheet_w, sheet_h, meta))
}

fn draw_text_5x7(buf: &mut [u8], w: u32, h: u32, x0: u32, y0: u32, text: &str, color: [u8; 3]) {
    let mut cx = x0;
    for ch in text.chars() {
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        for (ry, row_bits) in glyph.iter().enumerate() {
            for rx in 0..5u32 {
                if (row_bits & (1 << (4 - rx))) != 0 {
                    let px = cx + rx;
                    let py = y0 + ry as u32;
                    if px < w && py < h {
                        let idx = ((py * w + px) * 4) as usize;
                        buf[idx] = color[0];
                        buf[idx + 1] = color[1];
                        buf[idx + 2] = color[2];
                        buf[idx + 3] = 255;
                    }
                }
            }
        }
        cx += 6;
        if cx + 6 >= w {
            break;
        }
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x06, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        _ => [0x00; 7],
    }
}
