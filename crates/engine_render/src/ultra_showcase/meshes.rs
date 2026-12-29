//! Procedural LH Y-Up outward `CLOCKWISE`-wound meshes for the Way-A Ultra Showcase.

use crate::assets_skinned::{CpuSkinnedMeshData, SkinnedVertex};
use crate::rhi::{CpuMeshData, StaticVertex};
use core_math::{Aabb, Vec3, safe_normalize};
use core_schema::{BoneDefDto, SkeletonData};
use nalgebra::{Matrix4, Vector3};
use std::f32::consts::{PI, TAU};

fn push_v(verts: &mut Vec<StaticVertex>, p: [f32; 3], n: [f32; 3], uv: [f32; 2], t: [f32; 4]) {
    let nn = safe_normalize(&Vec3::from(n));
    verts.push(StaticVertex {
        position: p,
        normal: [nn.x, nn.y, nn.z],
        uv,
        tangent: t,
    });
}

fn push_quad_cw(
    verts: &mut Vec<StaticVertex>,
    idxs: &mut Vec<u32>,
    corners: [[f32; 3]; 4],
    n: [f32; 3],
    uv_max: [f32; 2],
) {
    // Given corners in CW order looking down outward normal n: (v1-v0) x (v2-v0) points along +n.
    let base = verts.len() as u32;
    let p0 = Vec3::from(corners[0]);
    let p1 = Vec3::from(corners[1]);
    let tan = safe_normalize(&(p1 - p0));
    let t = [tan.x, tan.y, tan.z, 1.0];
    let uvs = [
        [0.0, 0.0],
        [uv_max[0], 0.0],
        [uv_max[0], uv_max[1]],
        [0.0, uv_max[1]],
    ];
    for i in 0..4 {
        push_v(verts, corners[i], n, uvs[i], t);
    }
    idxs.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn finalize_mesh(name: &str, verts: Vec<StaticVertex>, indices: Vec<u32>) -> CpuMeshData {
    let mut bmin = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut bmax = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for v in &verts {
        let p = Vec3::from(v.position);
        bmin = Vec3::new(bmin.x.min(p.x), bmin.y.min(p.y), bmin.z.min(p.z));
        bmax = Vec3::new(bmax.x.max(p.x), bmax.y.max(p.y), bmax.z.max(p.z));
    }
    CpuMeshData {
        name: name.to_owned(),
        vertices: verts,
        indices,
        local_aabb: Aabb::new(bmin, bmax),
    }
}

/// Evaluates the showcase coastal island & submerged cove seabed height (LH Y-Up).
/// `sea_level_y = 0.0`: seabed dips to `-6.0m` for caustics, headland climbs to `+18.0m`.
pub fn showcase_terrain_height(x: f32, z: f32) -> f32 {
    // Open ocean cove in the +Z/+X front hemisphere; raised sanctuary island centered around (0, 0).
    let cove = ((x - 24.0) * 0.032).powi(2) + ((z - 28.0) * 0.032).powi(2);
    let shore_mask = (cove - 0.85).clamp(-1.0, 1.0);
    // Flat central plaza/sanctuary plateau around (0, -4) radius ~18m at y=1.8m.
    let plaza_d = x.hypot(z + 4.0);
    let plaza_w = (1.0 - ((plaza_d - 14.0) / 14.0).clamp(0.0, 1.0)).powi(2);
    // Dramatic cliff headland along -X / -Z rim.
    let ridge_d = ((x + 36.0) * 0.025).powi(2) + ((z + 32.0) * 0.024).powi(2);
    let ridge_h = (1.0 - ridge_d.clamp(0.0, 1.0)).powi(2) * 19.5;
    let rolling = (x * 0.085).sin() * (z * 0.075).cos() * 2.2 + (x * 0.21 + z * 0.17).sin() * 0.55;
    let base_h = shore_mask * 5.2 + rolling + ridge_h - 1.2;
    (base_h * (1.0 - plaza_w) + 1.8 * plaza_w).clamp(-6.0, 18.5)
}

/// `129×129` coastal island/cove CDLOD heightfield with `tangent.w = morph_delta`.
pub fn build_coastal_terrain() -> CpuMeshData {
    let n: usize = 129;
    let span = 140.0_f32;
    let half = span * 0.5;
    let step = span / (n - 1) as f32;
    let mut heights = vec![0.0_f32; n * n];
    for iz in 0..n {
        let z = -half + iz as f32 * step;
        for ix in 0..n {
            let x = -half + ix as f32 * step;
            heights[iz * n + ix] = showcase_terrain_height(x, z);
        }
    }
    let h_at = |ix: usize, iz: usize| heights[iz.min(n - 1) * n + ix.min(n - 1)];
    let mut verts = Vec::with_capacity(n * n);
    for iz in 0..n {
        let z = -half + iz as f32 * step;
        for ix in 0..n {
            let x = -half + ix as f32 * step;
            let y = h_at(ix, iz);
            let hl = h_at(ix.saturating_sub(1), iz);
            let hr = h_at((ix + 1).min(n - 1), iz);
            let hd = h_at(ix, iz.saturating_sub(1));
            let hu = h_at(ix, (iz + 1).min(n - 1));
            // LH Y-Up outward normal: cross((dx, dy, 0), (0, dz, dz)) -> wait:
            // dP/dx = (2*step, hr-hl, 0), dP/dz = (0, hu-hd, 2*step).
            // For upward +Y normal in LH, dP/dz × dP/dx = (hl-hr, 2*step, hd-hu).
            let norm = safe_normalize(&Vec3::new(hl - hr, 2.0 * step, hd - hu));
            // CDLOD morph delta vs coarse even-grid average.
            let coarse_y = 0.5
                * (h_at(ix & !1, iz & !1)
                    + h_at((ix + 1).min(n - 1) & !1, (iz + 1).min(n - 1) & !1));
            let morph_delta = coarse_y - y;
            push_v(
                &mut verts,
                [x, y, z],
                [norm.x, norm.y, norm.z],
                [ix as f32 / (n - 1) as f32, iz as f32 / (n - 1) as f32],
                [1.0, 0.0, 0.0, morph_delta],
            );
        }
    }
    let mut indices = Vec::with_capacity((n - 1) * (n - 1) * 6);
    for iz in 0..(n - 1) {
        for ix in 0..(n - 1) {
            let a = (iz * n + ix) as u32;
            let b = a + 1;
            let c = a + n as u32;
            let d = c + 1;
            // In LH Y-Up, (c - a) x (b - a) = (0,0,1) x (1,0,0) = (0, +1, 0).
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    finalize_mesh("ultra_coastal_terrain", verts, indices)
}

/// `128×128` displaced ocean grid (`220m × 220m` at `y = 0.0`).
pub fn build_ocean_grid() -> CpuMeshData {
    let n: usize = 128;
    let span = 220.0_f32;
    let half = span * 0.5;
    let step = span / (n - 1) as f32;
    let mut verts = Vec::with_capacity(n * n);
    for iz in 0..n {
        let z = -half + iz as f32 * step;
        for ix in 0..n {
            let x = -half + ix as f32 * step;
            let uv = [
                ix as f32 / (n - 1) as f32 * 4.0,
                iz as f32 / (n - 1) as f32 * 4.0,
            ];
            push_v(
                &mut verts,
                [x, 0.0, z],
                [0.0, 1.0, 0.0],
                uv,
                [1.0, 0.0, 0.0, 1.0],
            );
        }
    }
    let mut indices = Vec::with_capacity((n - 1) * (n - 1) * 6);
    for iz in 0..(n - 1) {
        for ix in 0..(n - 1) {
            let a = (iz * n + ix) as u32;
            let b = a + 1;
            let c = a + n as u32;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    finalize_mesh("ultra_ocean_grid", verts, indices)
}

/// Vertical waterfall sheet mesh (`width × height`).
pub fn build_waterfall_sheet(width: f32, height: f32) -> CpuMeshData {
    let (nx, ny) = (8usize, 16usize);
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    for iy in 0..=ny {
        let v = iy as f32 / ny as f32;
        let y = height * (1.0 - v);
        let z_arc = (1.0 - (1.0 - v).powi(2)) * 1.4;
        for ix in 0..=nx {
            let u = ix as f32 / nx as f32;
            let x = (u - 0.5) * width;
            push_v(
                &mut verts,
                [x, y, z_arc],
                [0.0, 0.15, 1.0],
                [u, v],
                [1.0, 0.0, 0.0, 1.0],
            );
        }
    }
    let stride = (nx + 1) as u32;
    for iy in 0..ny {
        for ix in 0..nx {
            let a = iy as u32 * stride + ix as u32;
            indices.extend_from_slice(&[a, a + stride, a + 1, a + 1, a + stride, a + stride + 1]);
        }
    }
    finalize_mesh("ultra_waterfall", verts, indices)
}

/// CW outward-wound box with custom half-extents & UV repeat.
pub fn build_box_cw(name: &str, half: [f32; 3], uv_tile: f32) -> CpuMeshData {
    let (hx, hy, hz) = (half[0], half[1], half[2]);
    let mut v = Vec::with_capacity(24);
    let mut i = Vec::with_capacity(36);
    push_quad_cw(
        &mut v,
        &mut i,
        [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]],
        [0.0, 0.0, 1.0],
        [uv_tile, uv_tile],
    );
    push_quad_cw(
        &mut v,
        &mut i,
        [
            [hx, -hy, -hz],
            [-hx, -hy, -hz],
            [-hx, hy, -hz],
            [hx, hy, -hz],
        ],
        [0.0, 0.0, -1.0],
        [uv_tile, uv_tile],
    );
    push_quad_cw(
        &mut v,
        &mut i,
        [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]],
        [1.0, 0.0, 0.0],
        [uv_tile, uv_tile],
    );
    push_quad_cw(
        &mut v,
        &mut i,
        [
            [-hx, -hy, -hz],
            [-hx, -hy, hz],
            [-hx, hy, hz],
            [-hx, hy, -hz],
        ],
        [-1.0, 0.0, 0.0],
        [uv_tile, uv_tile],
    );
    push_quad_cw(
        &mut v,
        &mut i,
        [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]],
        [0.0, 1.0, 0.0],
        [uv_tile, uv_tile],
    );
    push_quad_cw(
        &mut v,
        &mut i,
        [
            [-hx, -hy, -hz],
            [hx, -hy, -hz],
            [hx, -hy, hz],
            [-hx, -hy, hz],
        ],
        [0.0, -1.0, 0.0],
        [uv_tile, uv_tile],
    );
    finalize_mesh(name, v, i)
}

/// Smooth UV sphere verified to pass `(p1-p0).cross(p2-p0).dot(n) > 0`.
pub fn build_uv_sphere_cw(name: &str, radius: f32, segs: usize, rings: usize) -> CpuMeshData {
    let mut verts = Vec::with_capacity((segs + 1) * (rings + 1));
    let mut indices = Vec::with_capacity(segs * rings * 6);
    for ir in 0..=rings {
        let v = ir as f32 / rings as f32;
        let phi = v * PI;
        let (sp, cp) = phi.sin_cos();
        for is in 0..=segs {
            let u = is as f32 / segs as f32;
            let theta = u * TAU;
            let (st, ct) = theta.sin_cos();
            let n = [sp * ct, cp, sp * st];
            let p = [n[0] * radius, n[1] * radius, n[2] * radius];
            let t = [-st, 0.0, ct, 1.0];
            push_v(&mut verts, p, n, [u, 1.0 - v], t);
        }
    }
    let st = (segs + 1) as u32;
    for ir in 0..rings {
        for is in 0..segs {
            let a = ir as u32 * st + is as u32;
            let b = a + 1;
            let c = a + st;
            let d = c + 1;
            if ir > 0 {
                indices.extend_from_slice(&[a, b, c]);
            }
            if ir + 1 < rings {
                indices.extend_from_slice(&[b, d, c]);
            }
        }
    }
    finalize_mesh(name, verts, indices)
}

/// Faceted rocky basalt outcrop (`Triplanar` showcase mesh) with organic displacement.
pub fn build_cliff_outcrop(radius: f32, seed: f32) -> CpuMeshData {
    let mut m = build_uv_sphere_cw("ultra_cliff_outcrop", radius, 16, 12);
    for v in &mut m.vertices {
        let p = Vec3::from(v.position);
        let d = 1.0
            + 0.28 * (p.x * 1.1 + seed).sin() * (p.y * 0.9).cos()
            + 0.16 * (p.z * 1.7 - seed * 0.5).sin();
        v.position = [p.x * d, p.y * (d * 1.15), p.z * d];
    }
    // Recompute per-triangle outward normals to keep shading crisp and faceted.
    let mut accum = vec![Vec3::zeros(); m.vertices.len()];
    for tri in m.indices.chunks_exact(3) {
        let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        let p0 = Vec3::from(m.vertices[a].position);
        let p1 = Vec3::from(m.vertices[b].position);
        let p2 = Vec3::from(m.vertices[c].position);
        let n = (p1 - p0).cross(&(p2 - p0));
        accum[a] += n;
        accum[b] += n;
        accum[c] += n;
    }
    for (v, n) in m.vertices.iter_mut().zip(accum) {
        let nn = safe_normalize(&n);
        v.normal = [nn.x, nn.y, nn.z];
    }
    m
}

/// Tall hexagonal crystal obelisk (`TranslucentRefractive` showcase mesh).
pub fn build_crystal_obelisk(radius: f32, height: f32) -> CpuMeshData {
    let sides = 6usize;
    let mut v = Vec::new();
    let mut idx = Vec::new();
    let base_y = 0.0_f32;
    let shoulder_y = height * 0.72;
    let tip = [0.0, height, 0.0];
    let bot = [0.0, base_y, 0.0];
    for s in 0..sides {
        let a0 = s as f32 / sides as f32 * TAU;
        let a1 = (s + 1) as f32 / sides as f32 * TAU;
        let p0 = [a0.cos() * radius, base_y, a0.sin() * radius];
        let p1 = [a1.cos() * radius, base_y, a1.sin() * radius];
        let q0 = [
            a0.cos() * radius * 0.85,
            shoulder_y,
            a0.sin() * radius * 0.85,
        ];
        let q1 = [
            a1.cos() * radius * 0.85,
            shoulder_y,
            a1.sin() * radius * 0.85,
        ];
        let n_side = safe_normalize(
            &(Vec3::from(q0) - Vec3::from(p0)).cross(&(Vec3::from(q1) - Vec3::from(p0))),
        );
        push_quad_cw(
            &mut v,
            &mut idx,
            [p0, q0, q1, p1],
            [n_side.x, n_side.y, n_side.z],
            [1.0, 1.0],
        );
        let n_top = safe_normalize(
            &(Vec3::from(tip) - Vec3::from(q0)).cross(&(Vec3::from(q1) - Vec3::from(q0))),
        );
        let b = v.len() as u32;
        push_v(
            &mut v,
            q0,
            [n_top.x, n_top.y, n_top.z],
            [0.0, 0.0],
            [1.0, 0.0, 0.0, 1.0],
        );
        push_v(
            &mut v,
            tip,
            [n_top.x, n_top.y, n_top.z],
            [0.5, 1.0],
            [1.0, 0.0, 0.0, 1.0],
        );
        push_v(
            &mut v,
            q1,
            [n_top.x, n_top.y, n_top.z],
            [1.0, 0.0],
            [1.0, 0.0, 0.0, 1.0],
        );
        idx.extend_from_slice(&[b, b + 1, b + 2]);
        let b2 = v.len() as u32;
        push_v(
            &mut v,
            bot,
            [0.0, -1.0, 0.0],
            [0.5, 0.5],
            [1.0, 0.0, 0.0, 1.0],
        );
        push_v(
            &mut v,
            p0,
            [0.0, -1.0, 0.0],
            [0.0, 0.0],
            [1.0, 0.0, 0.0, 1.0],
        );
        push_v(
            &mut v,
            p1,
            [0.0, -1.0, 0.0],
            [1.0, 0.0],
            [1.0, 0.0, 0.0, 1.0],
        );
        idx.extend_from_slice(&[b2, b2 + 1, b2 + 2]);
    }
    finalize_mesh("ultra_crystal_obelisk", v, idx)
}

/// Multi-card foliage cluster (crossed double-sided cards, `CullMode::NONE` + wind sway).
pub fn build_foliage_cluster(width: f32, height: f32, cards: usize) -> CpuMeshData {
    let mut v = Vec::new();
    let mut idx = Vec::new();
    for c in 0..cards {
        let ang = (c as f32 / cards as f32) * PI;
        let (sa, ca) = ang.sin_cos();
        let hw = width * 0.5;
        let p0 = [-ca * hw, 0.0, -sa * hw];
        let p1 = [ca * hw, 0.0, sa * hw];
        let p2 = [ca * hw * 1.15, height, sa * hw * 1.15];
        let p3 = [-ca * hw * 1.15, height, -sa * hw * 1.15];
        let n = safe_normalize(&Vec3::new(-sa, 0.45, ca));
        push_quad_cw(
            &mut v,
            &mut idx,
            [p0, p1, p2, p3],
            [n.x, n.y, n.z],
            [1.0, 1.0],
        );
    }
    finalize_mesh("ultra_foliage_cluster", v, idx)
}

fn append_skinned_box(
    verts: &mut Vec<SkinnedVertex>,
    idx: &mut Vec<u32>,
    center: [f32; 3],
    half: [f32; 3],
    bone: u16,
) {
    let m = build_box_cw("part", half, 1.0);
    let base = verts.len() as u32;
    for sv in m.vertices {
        verts.push(SkinnedVertex {
            position: [
                sv.position[0] + center[0],
                sv.position[1] + center[1],
                sv.position[2] + center[2],
            ],
            normal: sv.normal,
            uv: sv.uv,
            tangent: sv.tangent,
            joints: [bone, 0, 0, 0],
            weights: [1.0, 0.0, 0.0, 0.0],
        });
    }
    for i in m.indices {
        idx.push(base + i);
    }
}

/// 12-bone articulated hero sentinel (`Skinned` archetype + `shadow_depth_skinned`).
pub fn build_skinned_sentinel() -> CpuSkinnedMeshData {
    let mut v = Vec::new();
    let mut i = Vec::new();
    // Bone IDs: 0=root, 1=pelvis, 2=spine, 3=chest, 4=head, 5=l_arm_u, 6=l_arm_l,
    // 7=r_arm_u, 8=r_arm_l, 9=l_leg, 10=r_leg, 11=hammer.
    append_skinned_box(&mut v, &mut i, [0.0, 0.12, 0.0], [0.55, 0.12, 0.55], 0);
    append_skinned_box(&mut v, &mut i, [0.0, 1.05, 0.0], [0.34, 0.18, 0.22], 1);
    append_skinned_box(&mut v, &mut i, [0.0, 1.45, 0.0], [0.30, 0.26, 0.20], 2);
    append_skinned_box(&mut v, &mut i, [0.0, 1.92, 0.0], [0.44, 0.30, 0.26], 3);
    append_skinned_box(&mut v, &mut i, [0.0, 2.48, 0.02], [0.22, 0.24, 0.22], 4);
    append_skinned_box(&mut v, &mut i, [-0.62, 1.96, 0.0], [0.16, 0.30, 0.16], 5);
    append_skinned_box(&mut v, &mut i, [-0.66, 1.42, 0.12], [0.14, 0.28, 0.14], 6);
    append_skinned_box(&mut v, &mut i, [0.62, 1.96, 0.0], [0.16, 0.30, 0.16], 7);
    append_skinned_box(&mut v, &mut i, [0.68, 1.48, 0.24], [0.14, 0.28, 0.14], 8);
    append_skinned_box(&mut v, &mut i, [-0.22, 0.54, 0.0], [0.15, 0.42, 0.16], 9);
    append_skinned_box(&mut v, &mut i, [0.22, 0.54, 0.0], [0.15, 0.42, 0.16], 10);
    // Golden hammer held in right hand.
    append_skinned_box(&mut v, &mut i, [0.74, 1.65, 0.48], [0.06, 0.72, 0.06], 11);
    append_skinned_box(&mut v, &mut i, [0.74, 2.42, 0.48], [0.26, 0.20, 0.38], 11);

    let names = [
        "root", "pelvis", "spine", "chest", "head", "l_arm_u", "l_arm_l", "r_arm_u", "r_arm_l",
        "l_leg", "r_leg", "hammer",
    ];
    let id4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let bones = names
        .iter()
        .enumerate()
        .map(|(bi, &bn)| BoneDefDto {
            name: bn.to_owned(),
            parent_index: if bi == 0 { None } else { Some((bi - 1).min(3)) },
            rest_local: core_math::Transform::IDENTITY,
            inverse_bind: id4,
            is_upper_body: (2..=8).contains(&bi) || bi == 11,
        })
        .collect();
    CpuSkinnedMeshData {
        name: "ultra_skinned_sentinel".to_owned(),
        vertices: v,
        indices: i,
        local_aabb: Aabb::new(Vec3::new(-1.0, 0.0, -0.7), Vec3::new(1.1, 2.8, 0.9)),
        has_tangents: true,
        skeleton: SkeletonData {
            schema_version: 2,
            name: "sentinel_rig12".to_owned(),
            bones,
        },
        embedded_clips: Vec::new(),
    }
}

/// Evaluates continuous procedural 12-bone animation palette for the hero sentinel.
pub fn evaluate_sentinel_bones(time_sec: f32) -> Vec<[[f32; 4]; 4]> {
    let mat_cols = |m: Matrix4<f32>| -> [[f32; 4]; 4] {
        [
            [m.m11, m.m21, m.m31, m.m41],
            [m.m12, m.m22, m.m32, m.m42],
            [m.m13, m.m23, m.m33, m.m43],
            [m.m14, m.m24, m.m34, m.m44],
        ]
    };
    let pivot_rot_x = |pivot: Vector3<f32>, ang: f32| -> Matrix4<f32> {
        Matrix4::new_translation(&pivot)
            * Matrix4::from_scaled_axis(Vector3::x() * ang)
            * Matrix4::new_translation(&(-pivot))
    };
    let breathe = (time_sec * 1.9).sin() * 0.035;
    let arm_swing = (time_sec * 1.4).sin() * 0.24;
    let hammer_raise = (time_sec * 1.4).sin() * 0.32 - 0.12;
    let id = Matrix4::identity();
    let chest = Matrix4::new_translation(&Vector3::new(0.0, breathe, 0.0));
    let head = chest * pivot_rot_x(Vector3::new(0.0, 2.25, 0.0), (time_sec * 0.9).sin() * 0.10);
    let r_arm = chest * pivot_rot_x(Vector3::new(0.62, 2.1, 0.0), hammer_raise);
    let l_arm = chest * pivot_rot_x(Vector3::new(-0.62, 2.1, 0.0), -arm_swing);
    vec![
        mat_cols(id),
        mat_cols(Matrix4::new_translation(&Vector3::new(
            0.0,
            breathe * 0.4,
            0.0,
        ))),
        mat_cols(Matrix4::new_translation(&Vector3::new(
            0.0,
            breathe * 0.7,
            0.0,
        ))),
        mat_cols(chest),
        mat_cols(head),
        mat_cols(l_arm),
        mat_cols(l_arm),
        mat_cols(r_arm),
        mat_cols(r_arm),
        mat_cols(id),
        mat_cols(id),
        mat_cols(r_arm),
    ]
}
