//! Native `1.0x` Display-Resolution UI / `swash` Korean TTF / `Sprite2D` overlay builder (`Phase 7-F`).

use crate::font::DynamicFontAtlas;
use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use crate::sprite2d::Sprite2dVertex;
use core_schema::{Sprite2dDrawCmd, UiDrawCmd};
use serde::{Deserialize, Serialize};

/// Pixel-space Korean/Latin text label drawn crisp at native `DisplayOutputExtent` (`1.0x`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HudTextLabel {
    pub text: String,
    pub x_px: f32,
    pub y_px: f32,
    pub color_rgba: [f32; 4],
}

/// Reserves a 2×2 solid white texel block in the bottom-right corner of the font atlas
/// so UI rectangles and `swash` font glyphs share a single texture bind.
pub fn stamp_white_pixel_corner(atlas_rgba: &mut [u8], atlas_size: u32) -> [f32; 4] {
    let s = atlas_size.max(4) as usize;
    for dy in 0..2 {
        for dx in 0..2 {
            let x = s - 2 + dx;
            let y = s - 2 + dy;
            let off = (y * s + x) * 4;
            if off + 3 < atlas_rgba.len() {
                atlas_rgba[off] = 255;
                atlas_rgba[off + 1] = 255;
                atlas_rgba[off + 2] = 255;
                atlas_rgba[off + 3] = 255;
            }
        }
    }
    let inv = 1.0 / atlas_size.max(4) as f32;
    let cx = (atlas_size.max(4) as f32 - 1.0) * inv;
    [cx, cx, 0.0, 0.0]
}

fn push_overlay_quad(
    verts: &mut Vec<Sprite2dVertex>,
    indices: &mut Vec<u32>,
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
) {
    let [x, y, w, h] = rect;
    let base = verts.len() as u32;
    let (qx, qy) = (x.round(), y.round());
    let [u0, v0, du, dv] = uv;
    verts.extend_from_slice(&[
        Sprite2dVertex {
            position: [qx, qy, 0.0],
            uv: [u0, v0],
            color,
        },
        Sprite2dVertex {
            position: [qx + w, qy, 0.0],
            uv: [u0 + du, v0],
            color,
        },
        Sprite2dVertex {
            position: [qx + w, qy + h, 0.0],
            uv: [u0 + du, v0 + dv],
            color,
        },
        Sprite2dVertex {
            position: [qx, qy + h, 0.0],
            uv: [u0, v0 + dv],
            color,
        },
    ]);
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Builds a single batched `Sprite2dVertex` + index buffer combining UI panels, 2D sprites,
/// and `swash` rasterized Korean/Latin glyph quads at native `1.0x` display pixels.
pub fn build_ui_and_text_overlay_mesh(
    ui_cmds: &[UiDrawCmd],
    sprites: &[Sprite2dDrawCmd],
    labels: &[HudTextLabel],
    font_atlas: &mut DynamicFontAtlas,
    white_pixel_uv: [f32; 4],
) -> (Vec<Sprite2dVertex>, Vec<u32>, usize) {
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    let mut glyphs_emitted = 0usize;

    for cmd in ui_cmds {
        let uv = if cmd.texture.is_some() {
            cmd.uv_rect
        } else {
            white_pixel_uv
        };
        push_overlay_quad(&mut verts, &mut indices, cmd.rect_xywh, uv, cmd.color_rgba);
    }

    for sp in sprites {
        push_overlay_quad(
            &mut verts,
            &mut indices,
            [
                sp.position_xy[0],
                sp.position_xy[1],
                sp.size_xy[0],
                sp.size_xy[1],
            ],
            white_pixel_uv,
            sp.color_rgba,
        );
    }

    for label in labels {
        let glyphs = font_atlas.rasterize_text(&label.text);
        let mut cursor_x = label.x_px;
        let baseline_y = label.y_px + 18.0;
        for g in glyphs {
            if g.size_px[0] > 0 && g.size_px[1] > 0 {
                let gx = cursor_x + g.bearing_px[0] as f32;
                let gy = baseline_y - g.bearing_px[1] as f32;
                push_overlay_quad(
                    &mut verts,
                    &mut indices,
                    [gx, gy, g.size_px[0] as f32, g.size_px[1] as f32],
                    g.uv_rect,
                    label.color_rgba,
                );
                glyphs_emitted += 1;
            }
            cursor_x += g.advance_px;
        }
    }

    (verts, indices, glyphs_emitted)
}

#[derive(Clone, Debug)]
pub struct UiOverlayFeature {
    pub enabled: bool,
    pub display_width: u32,
    pub display_height: u32,
}

impl Default for UiOverlayFeature {
    fn default() -> Self {
        Self {
            enabled: true,
            display_width: 640,
            display_height: 360,
        }
    }
}

impl RenderFeature for UiOverlayFeature {
    fn id(&self) -> &'static str {
        "ui_korean_hud_native_1x"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let disp = graph.get_or_create_resource(
            "display_output_1x",
            RgResourceKind::ColorAttachment,
            self.display_width,
            self.display_height,
            false,
        );
        builder.write(disp, RgUsage::WriteColor);
    }
}
