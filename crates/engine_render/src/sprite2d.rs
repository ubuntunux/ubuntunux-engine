//! First-class 2D / HD-2D `SpriteBatch` & `TileChunk` mesh builder (`Phase 3`, `ADR-008`).

use core_schema::{Sprite2dDrawCmd, TileChunk2d};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite2dVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Clone, Debug, Default)]
pub struct Sprite2dBatchMesh {
    pub vertices: Vec<Sprite2dVertex>,
    pub indices: Vec<u32>,
    pub draw_count: usize,
}

/// Deterministically sorts 2D sprites by `(z_layer, y_sort_key, texture)`.
pub fn sort_sprites_2d(sprites: &mut [Sprite2dDrawCmd]) {
    sprites.sort_by(|a, b| {
        a.z_layer
            .cmp(&b.z_layer)
            .then_with(|| a.y_sort_key.total_cmp(&b.y_sort_key))
            .then_with(|| a.texture.cmp(&b.texture))
    });
}

struct QuadParams {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    z: f32,
    uv: [f32; 4],
    color: [f32; 4],
    snap: bool,
}

fn push_quad(out: &mut Sprite2dBatchMesh, p: QuadParams) {
    let (qx, qy) = if p.snap {
        (p.x.round(), p.y.round())
    } else {
        (p.x, p.y)
    };
    let base = out.vertices.len() as u32;
    let [u0, v0, du, dv] = p.uv;
    out.vertices.extend_from_slice(&[
        Sprite2dVertex {
            position: [qx, qy, p.z],
            uv: [u0, v0],
            color: p.color,
        },
        Sprite2dVertex {
            position: [qx + p.w, qy, p.z],
            uv: [u0 + du, v0],
            color: p.color,
        },
        Sprite2dVertex {
            position: [qx + p.w, qy + p.h, p.z],
            uv: [u0 + du, v0 + dv],
            color: p.color,
        },
        Sprite2dVertex {
            position: [qx, qy + p.h, p.z],
            uv: [u0, v0 + dv],
            color: p.color,
        },
    ]);
    out.indices
        .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    out.draw_count += 1;
}

/// Builds a batched indexed mesh from sorted 2D sprite commands.
pub fn build_sprite_batch_mesh(sprites: &[Sprite2dDrawCmd]) -> Sprite2dBatchMesh {
    let mut sorted = sprites.to_vec();
    sort_sprites_2d(&mut sorted);
    let mut out = Sprite2dBatchMesh {
        vertices: Vec::with_capacity(sorted.len() * 4),
        indices: Vec::with_capacity(sorted.len() * 6),
        draw_count: 0,
    };
    for s in &sorted {
        push_quad(
            &mut out,
            QuadParams {
                x: s.position_xy[0],
                y: s.position_xy[1],
                w: s.size_xy[0],
                h: s.size_xy[1],
                z: s.z_layer as f32 * 0.01,
                uv: s.uv_rect,
                color: s.color_rgba,
                snap: s.pixel_snap,
            },
        );
    }
    out
}

/// Builds a pixel-snapped tilemap mesh from a [`TileChunk2d`] descriptor (`0` = empty tile).
pub fn build_tile_chunk_mesh(
    chunk: &TileChunk2d,
    atlas_cols: u32,
    atlas_rows: u32,
) -> Sprite2dBatchMesh {
    let cols = atlas_cols.max(1);
    let rows = atlas_rows.max(1);
    let du = 1.0 / cols as f32;
    let dv = 1.0 / rows as f32;
    let z = chunk.z_layer as f32 * 0.01;
    let mut out = Sprite2dBatchMesh::default();

    for ty in 0..chunk.height {
        for tx in 0..chunk.width {
            let idx = (ty * chunk.width + tx) as usize;
            let Some(&tile_id) = chunk.tile_indices.get(idx) else {
                continue;
            };
            if tile_id == 0 {
                continue;
            }
            let tid = u32::from(tile_id - 1);
            let ax = (tid % cols) as f32;
            let ay = ((tid / cols) % rows) as f32;
            push_quad(
                &mut out,
                QuadParams {
                    x: chunk.origin_xy[0] + tx as f32 * chunk.tile_size_px,
                    y: chunk.origin_xy[1] + ty as f32 * chunk.tile_size_px,
                    w: chunk.tile_size_px,
                    h: chunk.tile_size_px,
                    z,
                    uv: [ax * du, ay * dv, du, dv],
                    color: [1.0, 1.0, 1.0, 1.0],
                    snap: true,
                },
            );
        }
    }
    out
}
