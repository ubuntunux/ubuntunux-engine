//! Scene geometry, shaded heightfield texture, and standalone fallback helpers for `phase7f-verify`.

use core_math::{Aabb, Mat4, Vec3};
use core_schema::InMemoryAssetIo;
use engine_render::{CpuMeshData, CpuTextureData, MipSlice, StaticVertex, TextureFormat};
use engine_runtime::HeightFieldDto;

pub(crate) fn mat4_to_cols(m: &Mat4) -> [[f32; 4]; 4] {
    [
        [m.m11, m.m21, m.m31, m.m41],
        [m.m12, m.m22, m.m32, m.m42],
        [m.m13, m.m23, m.m33, m.m43],
        [m.m14, m.m24, m.m34, m.m44],
    ]
}

fn sample_hf_grid(hf: &HeightFieldDto, ix: i32, iz: i32) -> f32 {
    let w = hf.width as i32;
    let h = hf.height as i32;
    let cx = ix.clamp(0, w - 1) as usize;
    let cz = iz.clamp(0, h - 1) as usize;
    hf.heights
        .get(cz * hf.width as usize + cx)
        .copied()
        .unwrap_or(0.0)
}

fn sample_hf_bilinear(hf: &HeightFieldDto, u: f32, v: f32) -> f32 {
    let gx = u.clamp(0.0, 1.0) * (hf.width.saturating_sub(1)) as f32;
    let gz = v.clamp(0.0, 1.0) * (hf.height.saturating_sub(1)) as f32;
    let ix = gx.floor() as i32;
    let iz = gz.floor() as i32;
    let fx = gx - ix as f32;
    let fz = gz - iz as f32;
    let h00 = sample_hf_grid(hf, ix, iz);
    let h10 = sample_hf_grid(hf, ix + 1, iz);
    let h01 = sample_hf_grid(hf, ix, iz + 1);
    let h11 = sample_hf_grid(hf, ix + 1, iz + 1);
    let hx0 = h00 + (h10 - h00) * fx;
    let hx1 = h01 + (h11 - h01) * fx;
    hx0 + (hx1 - hx0) * fz
}

pub(crate) fn build_heightfield_mesh(hf: &HeightFieldDto) -> CpuMeshData {
    let w = hf.width as usize;
    let h = hf.height as usize;
    let mut vertices = Vec::with_capacity(w * h);
    let mut indices = Vec::with_capacity((w.saturating_sub(1)) * (h.saturating_sub(1)) * 6);
    for z in 0..h {
        for x in 0..w {
            let y = sample_hf_grid(hf, x as i32, z as i32);
            let hl = sample_hf_grid(hf, x as i32 - 1, z as i32);
            let hr = sample_hf_grid(hf, x as i32 + 1, z as i32);
            let hd = sample_hf_grid(hf, x as i32, z as i32 - 1);
            let hu = sample_hf_grid(hf, x as i32, z as i32 + 1);
            let n = Vec3::new(hl - hr, 2.0 * hf.cell_size_m, hd - hu).normalize();
            vertices.push(StaticVertex {
                position: [
                    hf.origin_xz[0] + x as f32 * hf.cell_size_m,
                    y,
                    hf.origin_xz[1] + z as f32 * hf.cell_size_m,
                ],
                normal: [n.x, n.y, n.z],
                uv: [
                    x as f32 / (w.max(2) - 1) as f32,
                    z as f32 / (h.max(2) - 1) as f32,
                ],
                tangent: [1.0, 0.0, 0.0, 1.0],
            });
        }
    }
    for z in 0..h.saturating_sub(1) {
        for x in 0..w.saturating_sub(1) {
            let i00 = (z * w + x) as u32;
            let i10 = i00 + 1;
            let i01 = i00 + w as u32;
            let i11 = i01 + 1;
            // Outward +Y clockwise winding in LH coordinates.
            indices.extend_from_slice(&[i00, i01, i11, i00, i11, i10]);
        }
    }
    CpuMeshData {
        name: "hfield_terrain".to_owned(),
        vertices,
        indices,
        local_aabb: Aabb::new(
            Vec3::new(hf.origin_xz[0], -1.0, hf.origin_xz[1]),
            Vec3::new(
                hf.origin_xz[0] + w as f32 * hf.cell_size_m,
                6.0,
                hf.origin_xz[1] + h as f32 * hf.cell_size_m,
            ),
        ),
    }
}

/// Builds a `128×128` display-encoded (`Rgba8Unorm`) shaded crater-lake texture directly from `.hfield`.
pub(crate) fn build_heightfield_shaded_texture(hf: &HeightFieldDto) -> CpuTextureData {
    let size = 128u32;
    let mut bytes = Vec::with_capacity((size * size * 4) as usize);
    let sun = Vec3::new(-0.55, 0.62, 0.56).normalize();
    let step = 1.0 / size as f32;
    let world_span = (hf.width.max(2) - 1) as f32 * hf.cell_size_m;

    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) * step;
            let v = (y as f32 + 0.5) * step;
            let h = sample_hf_bilinear(hf, u, v);
            let hl = sample_hf_bilinear(hf, u - step, v);
            let hr = sample_hf_bilinear(hf, u + step, v);
            let hd = sample_hf_bilinear(hf, u, v - step);
            let hu = sample_hf_bilinear(hf, u, v + step);
            let normal = Vec3::new(hl - hr, 2.0 * step * world_span, hd - hu).normalize();
            let ndl = normal.dot(&sun).max(0.0);
            let shade = 0.42 + 0.68 * ndl;

            let mut rgb = if h <= 0.05 {
                // Central crater lake basin: deep turquoise water.
                [0.14_f32, 0.42, 0.54]
            } else if h < 1.1 {
                // Wet volcanic shoreline & lower slope.
                let t = ((h - 0.05) / 1.05).clamp(0.0, 1.0);
                [0.28 + 0.16 * t, 0.30 + 0.10 * t, 0.28 + 0.06 * t]
            } else {
                // Sunlit basalt & moss crater rim.
                let t = ((h - 1.1) / 1.6).clamp(0.0, 1.0);
                [0.44 - 0.06 * t, 0.42 + 0.08 * t, 0.34 - 0.04 * t]
            };

            // Subtle world-grid contour lines for spatial depth readability.
            let gx = (u * 16.0).fract();
            let gz = (v * 16.0).fract();
            if gx < 0.05 || gz < 0.05 {
                rgb[0] *= 0.84;
                rgb[1] *= 0.84;
                rgb[2] *= 0.84;
            }
            if h > 0.08 {
                let c_band = (h * 2.0).fract();
                if c_band < 0.07 {
                    rgb[0] *= 0.86;
                    rgb[1] *= 0.86;
                    rgb[2] *= 0.86;
                }
            }

            bytes.push((rgb[0] * shade * 255.0).clamp(0.0, 255.0) as u8);
            bytes.push((rgb[1] * shade * 255.0).clamp(0.0, 255.0) as u8);
            bytes.push((rgb[2] * shade * 255.0).clamp(0.0, 255.0) as u8);
            bytes.push(255);
        }
    }

    let len = bytes.len();
    CpuTextureData {
        name: "hfield_shaded_albedo".to_owned(),
        width: size,
        height: size,
        format: TextureFormat::Rgba8Unorm,
        mips: vec![MipSlice {
            level: 0,
            width: size,
            height: size,
            offset: 0,
            size: len,
        }],
        bytes,
    }
}

pub(crate) fn make_unorm_checker_texture(
    size: u32,
    tile: u32,
    a: [u8; 4],
    b: [u8; 4],
) -> CpuTextureData {
    let mut bytes = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let pick = ((x / tile) + (y / tile)).is_multiple_of(2);
            bytes.extend_from_slice(if pick { &a } else { &b });
        }
    }
    let len = bytes.len();
    CpuTextureData {
        name: "actor_unorm_checker".to_owned(),
        width: size,
        height: size,
        format: TextureFormat::Rgba8Unorm,
        mips: vec![MipSlice {
            level: 0,
            width: size,
            height: size,
            offset: 0,
            size: len,
        }],
        bytes,
    }
}

pub(crate) fn region_laplacian_sharpness(
    rgba: &[u8],
    w: u32,
    x0: u32,
    y0: u32,
    rw: u32,
    rh: u32,
) -> f64 {
    let lum = |x: u32, y: u32| -> f64 {
        let i = ((y * w + x) * 4) as usize;
        rgba[i] as f64 * 0.2126 + rgba[i + 1] as f64 * 0.7152 + rgba[i + 2] as f64 * 0.0722
    };
    let mut sum = 0.0;
    let mut count = 0u64;
    for y in (y0 + 1)..(y0 + rh - 1) {
        for x in (x0 + 1)..(x0 + rw - 1) {
            let lap =
                (4.0 * lum(x, y) - lum(x - 1, y) - lum(x + 1, y) - lum(x, y - 1) - lum(x, y + 1))
                    .abs();
            sum += lap;
            count += 1;
        }
    }
    sum / count.max(1) as f64
}

pub(crate) fn standalone_fallback_vfs() -> InMemoryAssetIo {
    let mut mem = InMemoryAssetIo::new();
    let _ = mem.insert(
        "assets/scenes/standalone_demo.scene",
        br#"{
            "schema_version": 2,
            "scene_id": "standalone_demo",
            "dummy_placeholder": false,
            "actors": [
                {"id": "vanguard_box", "mesh_path": "assets/meshes/engine/unit_cube.gltf", "material_path": "assets/material_instances/vanguard.matinst", "transform": [0.0, 0.0, -4.0]},
                {"id": "boss_box", "mesh_path": "assets/meshes/engine/unit_cube.gltf", "material_path": "assets/material_instances/boss.matinst", "transform": [0.0, 0.0, 3.5]}
            ],
            "lights": [{"name": "sun", "kind": "directional", "color_rgb": [1.0, 0.9, 0.8], "intensity": 1.2, "direction": [-0.5, 0.4, 0.7]}]
        }"#.to_vec(),
    );
    let _ = mem.insert(
        "assets/material_instances/vanguard.matinst",
        br#"{"material_name":"static_pbr","material_parameters":{}}"#.to_vec(),
    );
    let _ = mem.insert(
        "assets/material_instances/boss.matinst",
        br#"{"material_name":"static_pbr","material_parameters":{}}"#.to_vec(),
    );
    mem
}
