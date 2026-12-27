use crate::rhi::{CpuMeshData, CpuTextureData, MipSlice, StaticVertex, TextureFormat};
use core_math::Aabb;
use std::f32::consts::TAU;

#[allow(clippy::too_many_arguments)]
fn push_cw_quad(
    vertices: &mut Vec<StaticVertex>,
    indices: &mut Vec<u32>,
    p0: [f32; 3],
    p1: [f32; 3],
    p2: [f32; 3],
    p3: [f32; 3],
    normal: [f32; 3],
    uv_scale: [f32; 2],
) {
    let base = vertices.len() as u32;
    let tangent = [1.0, 0.0, 0.0, 1.0];
    vertices.push(StaticVertex {
        position: p0,
        normal,
        uv: [0.0, 0.0],
        tangent,
    });
    vertices.push(StaticVertex {
        position: p1,
        normal,
        uv: [uv_scale[0], 0.0],
        tangent,
    });
    vertices.push(StaticVertex {
        position: p2,
        normal,
        uv: [uv_scale[0], uv_scale[1]],
        tangent,
    });
    vertices.push(StaticVertex {
        position: p3,
        normal,
        uv: [0.0, uv_scale[1]],
        tangent,
    });
    // Outward CLOCKWISE in LH Y-Up space: (p1-p0) x (p2-p0) aligns with normal.
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn append_box_at(
    vertices: &mut Vec<StaticVertex>,
    indices: &mut Vec<u32>,
    center: [f32; 3],
    half_extents: [f32; 3],
) {
    let [cx, cy, cz] = center;
    let [hx, hy, hz] = half_extents;
    let x0 = cx - hx;
    let x1 = cx + hx;
    let y0 = cy - hy;
    let y1 = cy + hy;
    let z0 = cz - hz;
    let z1 = cz + hz;

    // +Y top
    push_cw_quad(
        vertices,
        indices,
        [x0, y1, z1],
        [x1, y1, z1],
        [x1, y1, z0],
        [x0, y1, z0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0],
    );
    // -Y bottom
    push_cw_quad(
        vertices,
        indices,
        [x0, y0, z0],
        [x1, y0, z0],
        [x1, y0, z1],
        [x0, y0, z1],
        [0.0, -1.0, 0.0],
        [1.0, 1.0],
    );
    // +Z front
    push_cw_quad(
        vertices,
        indices,
        [x1, y0, z1],
        [x1, y1, z1],
        [x0, y1, z1],
        [x0, y0, z1],
        [0.0, 0.0, 1.0],
        [1.0, 1.0],
    );
    // -Z back
    push_cw_quad(
        vertices,
        indices,
        [x0, y0, z0],
        [x0, y1, z0],
        [x1, y1, z0],
        [x1, y0, z0],
        [0.0, 0.0, -1.0],
        [1.0, 1.0],
    );
    // +X right
    push_cw_quad(
        vertices,
        indices,
        [x1, y0, z0],
        [x1, y1, z0],
        [x1, y1, z1],
        [x1, y0, z1],
        [1.0, 0.0, 0.0],
        [1.0, 1.0],
    );
    // -X left
    push_cw_quad(
        vertices,
        indices,
        [x0, y0, z1],
        [x0, y1, z1],
        [x0, y1, z0],
        [x0, y0, z0],
        [-1.0, 0.0, 0.0],
        [1.0, 1.0],
    );
}

/// Builds a procedural axis-aligned box with outward `CLOCKWISE` winding (LH Y-Up).
pub fn build_procedural_box_mesh(half_extents: [f32; 3], y_offset: f32) -> CpuMeshData {
    let mut vertices = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    append_box_at(
        &mut vertices,
        &mut indices,
        [0.0, y_offset, 0.0],
        half_extents,
    );
    let points: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
    CpuMeshData {
        name: "procedural_box".to_owned(),
        vertices,
        indices,
        local_aabb: Aabb::from_points(&points),
    }
}

/// Builds a procedural cylinder (e.g., forge arena floor disc) with outward `CLOCKWISE` winding.
pub fn build_procedural_cylinder_mesh(
    radius: f32,
    height: f32,
    y_offset: f32,
    segments: u32,
) -> CpuMeshData {
    let segs = segments.max(6);
    let y_bot = y_offset - height * 0.5;
    let y_top = y_offset + height * 0.5;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();

    // Top cap center
    let top_center = vertices.len() as u32;
    vertices.push(StaticVertex {
        position: [0.0, y_top, 0.0],
        normal: [0.0, 1.0, 0.0],
        uv: [0.5, 0.5],
        tangent: [1.0, 0.0, 0.0, 1.0],
    });
    for i in 0..=segs {
        let angle = (i as f32 / segs as f32) * TAU;
        let (s, c) = angle.sin_cos();
        vertices.push(StaticVertex {
            position: [c * radius, y_top, s * radius],
            normal: [0.0, 1.0, 0.0],
            uv: [c * 0.5 + 0.5, s * 0.5 + 0.5],
            tangent: [1.0, 0.0, 0.0, 1.0],
        });
    }
    for i in 0..segs {
        indices.extend_from_slice(&[top_center, top_center + 1 + i + 1, top_center + 1 + i]);
    }

    // Side wall quads
    let side_base = vertices.len() as u32;
    for i in 0..=segs {
        let t = i as f32 / segs as f32;
        let angle = t * TAU;
        let (s, c) = angle.sin_cos();
        let n = [c, 0.0, s];
        vertices.push(StaticVertex {
            position: [c * radius, y_bot, s * radius],
            normal: n,
            uv: [t * 4.0, 0.0],
            tangent: [-s, 0.0, c, 1.0],
        });
        vertices.push(StaticVertex {
            position: [c * radius, y_top, s * radius],
            normal: n,
            uv: [t * 4.0, 1.0],
            tangent: [-s, 0.0, c, 1.0],
        });
    }
    for i in 0..segs {
        let b0 = side_base + i * 2;
        let t0 = b0 + 1;
        let b1 = b0 + 2;
        let t1 = b0 + 3;
        indices.extend_from_slice(&[b0, t1, b1, b0, t0, t1]);
    }

    let points: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
    CpuMeshData {
        name: "procedural_cylinder".to_owned(),
        vertices,
        indices,
        local_aabb: Aabb::from_points(&points),
    }
}

/// Builds a readable composite 3D combatant silhouette (legs, torso, pauldrons, head, weapon).
pub fn build_procedural_hammer_fighter_mesh(half_extents: [f32; 3]) -> CpuMeshData {
    let [hx, hy, hz] = half_extents;
    let total_h = hy * 2.0;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();

    // Boots / legs
    append_box_at(
        &mut vertices,
        &mut indices,
        [-hx * 0.36, total_h * 0.22, 0.0],
        [hx * 0.25, total_h * 0.22, hz * 0.35],
    );
    append_box_at(
        &mut vertices,
        &mut indices,
        [hx * 0.36, total_h * 0.22, 0.0],
        [hx * 0.25, total_h * 0.22, hz * 0.35],
    );
    // Torso
    append_box_at(
        &mut vertices,
        &mut indices,
        [0.0, total_h * 0.59, 0.0],
        [hx * 0.85, total_h * 0.22, hz * 0.58],
    );
    // Shoulder pauldrons
    append_box_at(
        &mut vertices,
        &mut indices,
        [-hx * 0.92, total_h * 0.72, 0.0],
        [hx * 0.28, total_h * 0.11, hz * 0.48],
    );
    append_box_at(
        &mut vertices,
        &mut indices,
        [hx * 0.92, total_h * 0.72, 0.0],
        [hx * 0.28, total_h * 0.11, hz * 0.48],
    );
    // Helmet / head
    append_box_at(
        &mut vertices,
        &mut indices,
        [0.0, total_h * 0.90, 0.03],
        [hx * 0.38, total_h * 0.10, hz * 0.42],
    );
    // Hammer shaft extending forward-right (+X, +Z)
    append_box_at(
        &mut vertices,
        &mut indices,
        [hx * 1.15, total_h * 0.58, hz * 1.05],
        [hx * 0.09, total_h * 0.05, hz * 1.35],
    );
    // Hammer head
    append_box_at(
        &mut vertices,
        &mut indices,
        [hx * 1.15, total_h * 0.60, hz * 2.35],
        [hx * 0.52, total_h * 0.16, hz * 0.36],
    );

    let points: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
    CpuMeshData {
        name: "procedural_hammer_fighter".to_owned(),
        vertices,
        indices,
        local_aabb: Aabb::from_points(&points),
    }
}

/// Builds a 1x1 solid RGBA8 sRGB texture.
pub fn build_solid_rgba_texture(rgba: [u8; 4]) -> CpuTextureData {
    CpuTextureData {
        name: "procedural_solid".to_owned(),
        width: 1,
        height: 1,
        format: TextureFormat::Rgba8Srgb,
        mips: vec![MipSlice {
            level: 0,
            width: 1,
            height: 1,
            offset: 0,
            size: 4,
        }],
        bytes: rgba.to_vec(),
    }
}

/// Builds a procedural checkerboard RGBA8 sRGB texture (great for arena floors and debug lookdev).
pub fn build_procedural_checker_texture(
    size: u32,
    tile: u32,
    color_a: [u8; 4],
    color_b: [u8; 4],
) -> CpuTextureData {
    let s = size.max(2);
    let t = tile.max(1);
    let mut bytes = Vec::with_capacity((s * s * 4) as usize);
    for y in 0..s {
        for x in 0..s {
            let pick = ((x / t) + (y / t)).is_multiple_of(2);
            let c = if pick { color_a } else { color_b };
            bytes.extend_from_slice(&c);
        }
    }
    CpuTextureData {
        name: "procedural_checker".to_owned(),
        width: s,
        height: s,
        format: TextureFormat::Rgba8Srgb,
        mips: vec![MipSlice {
            level: 0,
            width: s,
            height: s,
            offset: 0,
            size: bytes.len(),
        }],
        bytes,
    }
}
