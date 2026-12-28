//! Default arena scene lighting, decals, ambient ember particles, aura ribbon trail,
//! and native `1.0x` `swash` Korean HUD atlas initialization for `FullGraphicsRuntime`.

use crate::font::{DynamicFontAtlas, KOREAN_FONT_CANDIDATE_PATHS};
use crate::passes::{
    DeferredDecalGpu, FxVertex, GpuParticleState, LightDataGpu, stamp_white_pixel_corner,
};
use crate::procedural::build_solid_rgba_texture;
use crate::rhi::{CpuTextureData, MipSlice, TextureFormat};
use core_math::Vec3;

pub(crate) const MAX_PARTICLES: usize = 256;

pub(crate) fn make_rgba8_texture(name: &str, size: u32, rgba: Vec<u8>) -> CpuTextureData {
    let len = rgba.len();
    CpuTextureData {
        name: name.to_owned(),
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
        bytes: rgba,
    }
}

pub(crate) fn init_hud_atlas() -> (Option<DynamicFontAtlas>, [f32; 4], CpuTextureData) {
    let mut atlas_opt = None;
    for path in KOREAN_FONT_CANDIDATE_PATHS {
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(mut a) = DynamicFontAtlas::from_font_bytes(bytes, 0, 512, 18.0)
        {
            let _ = a.rasterize_text("황금해머 · 실시간 풀 그래픽스");
            atlas_opt = Some(a);
            break;
        }
    }
    if let Some(a) = atlas_opt {
        let sz = a.atlas_size();
        let mut rgba = a.atlas_rgba8().to_vec();
        let white_uv = stamp_white_pixel_corner(&mut rgba, sz);
        let tex = make_rgba8_texture("hud_font_atlas", sz, rgba);
        (Some(a), white_uv, tex)
    } else {
        let fallback = build_solid_rgba_texture([255, 255, 255, 255]);
        (None, [0.5, 0.5, 0.0, 0.0], fallback)
    }
}

pub(crate) fn build_ambient_embers() -> Vec<GpuParticleState> {
    let mut out = Vec::with_capacity(MAX_PARTICLES);
    for i in 0..MAX_PARTICLES {
        let fi = i as f32;
        let angle = fi * 2.399_963_2;
        let radius = 1.6 + (fi % 17.0) * 0.62;
        let height = 0.25 + ((fi * 0.37) % 4.5);
        out.push(GpuParticleState {
            pos_life: [
                angle.cos() * radius,
                height,
                angle.sin() * radius,
                2.5 + (fi % 5.0) * 0.6,
            ],
            vel_age: [
                angle.sin() * 0.35,
                0.75 + (fi % 4.0) * 0.22,
                -angle.cos() * 0.35,
                (fi * 0.19) % 2.4,
            ],
            color_start: [2.4, 1.35, 0.32, 0.85],
            color_end: [1.4, 0.25, 0.08, 0.0],
            size_flags: [0.06, 0.01, -0.05, 1.0],
        });
    }
    out
}

pub(crate) fn default_forge_lights(cam_pos: Vec3, time_sec: f32) -> Vec<LightDataGpu> {
    let flicker = 1.0 + 0.12 * (time_sec * 5.2).sin();
    let specs: [([f32; 3], f32, [f32; 3], f32); 4] = [
        ([-5.5, 2.2, -2.5], 12.0, [1.0, 0.56, 0.18], 6.5 * flicker),
        ([5.5, 2.2, -2.5], 12.0, [1.0, 0.52, 0.16], 6.2 / flicker),
        ([0.0, 2.6, 5.8], 14.0, [0.35, 0.62, 1.0], 4.8),
        ([0.0, 1.6, 0.0], 9.0, [1.0, 0.78, 0.32], 3.8 * flicker),
    ];
    specs
        .into_iter()
        .map(|(p, rad, col, inten)| LightDataGpu {
            position_radius: [p[0] - cam_pos.x, p[1] - cam_pos.y, p[2] - cam_pos.z, rad],
            color_intensity: [col[0], col[1], col[2], inten],
            dir_type: [0.0, -1.0, 0.0, 0.0],
        })
        .collect()
}

pub(crate) fn default_arena_decals(cam_pos: Vec3) -> Vec<DeferredDecalGpu> {
    vec![
        DeferredDecalGpu::axis_aligned(
            [-cam_pos.x, -cam_pos.y, -cam_pos.z],
            [2.6, 0.6, 2.6],
            [0.92, 0.68, 0.24],
            0.32,
            0.32,
            0.78,
            0,
            0.65,
        ),
        DeferredDecalGpu::axis_aligned(
            [-2.2 - cam_pos.x, -cam_pos.y, -1.4 - cam_pos.z],
            [1.6, 0.5, 1.6],
            [0.14, 0.10, 0.08],
            0.42,
            0.85,
            0.05,
            0,
            0.65,
        ),
    ]
}

pub(crate) fn build_aura_ribbon_verts(cam_pos: Vec3, time_sec: f32) -> Vec<FxVertex> {
    let segs = 24usize;
    let mut out = Vec::with_capacity(segs * 6);
    for i in 0..segs {
        let t0 = i as f32 / segs as f32;
        let t1 = (i + 1) as f32 / segs as f32;
        let a0 = time_sec * 1.4 + t0 * 2.2;
        let a1 = time_sec * 1.4 + t1 * 2.2;
        let r = 3.2;
        let y0 = 1.15 + (a0 * 2.0).sin() * 0.28;
        let y1 = 1.15 + (a1 * 2.0).sin() * 0.28;
        let p0 = [
            a0.cos() * r - cam_pos.x,
            y0 - cam_pos.y,
            a0.sin() * r - cam_pos.z,
        ];
        let p1 = [
            a1.cos() * r - cam_pos.x,
            y1 - cam_pos.y,
            a1.sin() * r - cam_pos.z,
        ];
        let hw = 0.09 * (1.0 - (t0 - 0.5).abs() * 1.6).max(0.15);
        let c0 = [
            2.2,
            1.35,
            0.35,
            0.45 * (1.0 - (t0 - 0.5).abs() * 1.8).max(0.05),
        ];
        let c1 = [
            2.2,
            1.35,
            0.35,
            0.45 * (1.0 - (t1 - 0.5).abs() * 1.8).max(0.05),
        ];
        let v = |p: [f32; 3], dy: f32, u: f32, w: f32, c: [f32; 4]| FxVertex {
            pos_pad: [p[0], p[1] + dy, p[2], 0.0],
            uv_mode: [u, w, 1.0, 0.0],
            color: c,
        };
        out.extend_from_slice(&[
            v(p0, -hw, t0, 0.0, c0),
            v(p1, -hw, t1, 0.0, c1),
            v(p1, hw, t1, 1.0, c1),
            v(p0, -hw, t0, 0.0, c0),
            v(p1, hw, t1, 1.0, c1),
            v(p0, hw, t0, 1.0, c0),
        ]);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn rebuild_overlay_mesh(
    font_atlas: Option<&mut DynamicFontAtlas>,
    white_uv: &mut [f32; 4],
    hud_title: &str,
    hud_subline: &str,
    extra_labels: &[crate::passes::HudTextLabel],
    ui_primitives: &[core_schema::UiDrawCmd],
    sprites_2d: &[core_schema::Sprite2dDrawCmd],
) -> (
    Vec<crate::sprite2d::Sprite2dVertex>,
    Vec<u32>,
    Option<CpuTextureData>,
) {
    let Some(atlas) = font_atlas else {
        return (Vec::new(), Vec::new(), None);
    };
    let mut labels = Vec::with_capacity(2 + extra_labels.len());
    labels.push(crate::passes::HudTextLabel {
        text: hud_title.to_owned(),
        x_px: 26.0,
        y_px: 72.0,
        color_rgba: [1.0, 0.94, 0.72, 0.98],
    });
    labels.push(crate::passes::HudTextLabel {
        text: hud_subline.to_owned(),
        x_px: 26.0,
        y_px: 96.0,
        color_rgba: [0.84, 0.91, 1.0, 0.92],
    });
    labels.extend_from_slice(extra_labels);
    let prev_glyphs = atlas.glyph_count();
    let (verts, indices, _) = crate::passes::build_ui_and_text_overlay_mesh(
        ui_primitives,
        sprites_2d,
        &labels,
        atlas,
        *white_uv,
    );
    let new_tex = if atlas.glyph_count() != prev_glyphs {
        let sz = atlas.atlas_size();
        let mut rgba = atlas.atlas_rgba8().to_vec();
        *white_uv = stamp_white_pixel_corner(&mut rgba, sz);
        Some(make_rgba8_texture("hud_font_atlas", sz, rgba))
    } else {
        None
    };
    (verts, indices, new_tex)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_instance_list(
    draws: &[core_schema::DrawItem],
    mesh_slices: &std::collections::BTreeMap<
        core_ids::AssetGuid,
        crate::rhi_vk::arena::MeshArenaSlice,
    >,
    mat_slots: &std::collections::BTreeMap<
        core_ids::AssetGuid,
        (u32, crate::rhi::MaterialParams, Option<core_ids::AssetGuid>),
    >,
    prev_models: &mut std::collections::BTreeMap<u64, [[f32; 4]; 4]>,
    fallback_mesh: crate::rhi_vk::arena::MeshArenaSlice,
    fallback_mat: u32,
    cam_pos: Vec3,
    max_instances: usize,
) -> (Vec<crate::rhi_vk::bindless::InstanceDataGpu>, u64) {
    let mut instances = Vec::with_capacity(draws.len());
    let mut triangle_count = 0u64;
    let mut next_prev = std::collections::BTreeMap::new();
    for draw in draws.iter().take(max_instances) {
        let slice = mesh_slices
            .get(&draw.mesh)
            .copied()
            .unwrap_or(fallback_mesh);
        let mat_idx = mat_slots
            .get(&draw.material)
            .map(|(s, _, _)| *s)
            .unwrap_or(fallback_mat);
        let key = (draw.entity.index as u64) | ((draw.entity.generation as u64) << 32);
        let prev_cr = prev_models
            .get(&key)
            .copied()
            .unwrap_or(draw.camera_relative_matrix);
        next_prev.insert(key, draw.camera_relative_matrix);
        let center = (draw.world_aabb.min + draw.world_aabb.max) * 0.5 - cam_pos;
        let rad = (draw.world_aabb.max - draw.world_aabb.min).norm() * 0.5;
        let idx = instances.len() as u32;
        instances.push(crate::rhi_vk::bindless::InstanceDataGpu {
            camera_relative_model: draw.camera_relative_matrix,
            prev_camera_relative_model: prev_cr,
            bounds_center_radius: [center.x, center.y, center.z, rad.max(0.25)],
            mesh_material_skin: [mat_idx, 0, 0, 1.0_f32.to_bits()],
            draw_cmd_template: [
                slice.index_count,
                slice.first_index,
                slice.vertex_offset as u32,
                idx,
            ],
        });
        triangle_count += u64::from(slice.index_count / 3);
    }
    *prev_models = next_prev;
    (instances, triangle_count)
}

pub(crate) fn upload_particle_bursts(
    dev: &ash::Device,
    ssbo: &crate::rhi_vk::resources::GpuBuffer,
    bursts: Vec<GpuParticleState>,
    burst_cursor: &mut usize,
    cam_pos: Vec3,
) {
    let stride = std::mem::size_of::<GpuParticleState>();
    for p in bursts {
        let mut rel = p;
        rel.pos_life[0] -= cam_pos.x;
        rel.pos_life[1] -= cam_pos.y;
        rel.pos_life[2] -= cam_pos.z;
        let slot = *burst_cursor % MAX_PARTICLES;
        *burst_cursor = (*burst_cursor + 1) % MAX_PARTICLES;
        let _ = ssbo.write_bytes_at_offset(
            dev,
            (slot * stride) as u64,
            crate::rhi_vk::bindless::as_pod_bytes(std::slice::from_ref(&rel)),
        );
    }
}
