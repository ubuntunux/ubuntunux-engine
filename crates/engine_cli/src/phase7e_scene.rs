//! Procedural test scene & Laplacian sharpness metric for `phase7e-verify`.

use anyhow::Result;
use core_math::{Mat4, Transform, Vec3};
use engine_render::{
    GlobalFrameUniform, InstanceDataGpu, MaterialDataGpu, MeshArenaSlice, PostFxChainPass,
    SHADING_DEFAULT_LIT, build_procedural_box_mesh, build_procedural_checker_texture,
    build_procedural_cylinder_mesh, build_procedural_hammer_fighter_mesh,
};

fn mat4_to_cols(m: &Mat4) -> [[f32; 4]; 4] {
    [
        [m.m11, m.m21, m.m31, m.m41],
        [m.m12, m.m22, m.m32, m.m42],
        [m.m13, m.m23, m.m33, m.m43],
        [m.m14, m.m24, m.m34, m.m44],
    ]
}

pub(crate) fn mean_laplacian_sharpness(rgba: &[u8], w: u32, h: u32) -> f64 {
    let lum = |x: u32, y: u32| -> f64 {
        let i = ((y * w + x) * 4) as usize;
        rgba[i] as f64 * 0.2126 + rgba[i + 1] as f64 * 0.7152 + rgba[i + 2] as f64 * 0.0722
    };
    let mut sum = 0.0;
    let mut count = 0u64;
    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let lap =
                (4.0 * lum(x, y) - lum(x - 1, y) - lum(x + 1, y) - lum(x, y - 1) - lum(x, y + 1))
                    .abs();
            sum += lap;
            count += 1;
        }
    }
    sum / count.max(1) as f64
}

#[allow(clippy::type_complexity)]
pub(crate) fn build_scene_geometry(
    pass: &mut PostFxChainPass,
) -> Result<(
    Vec<InstanceDataGpu>,
    Vec<MaterialDataGpu>,
    Vec<(MeshArenaSlice, u32)>,
    GlobalFrameUniform,
    [[f32; 4]; 4],
)> {
    let mesh_floor = pass.append_mesh(&build_procedural_box_mesh([12.0, 0.2, 12.0], 0.0))?;
    let mesh_hero = pass.append_mesh(&build_procedural_hammer_fighter_mesh([0.92, 0.72, 0.28]))?;
    let mesh_pillar = pass.append_mesh(&build_procedural_cylinder_mesh(0.65, 3.4, 1.7, 16))?;
    let mesh_box = pass.append_mesh(&build_procedural_box_mesh([1.1, 1.1, 1.1], 0.0))?;

    let tex_check = pass.register_texture(&build_procedural_checker_texture(
        128,
        8,
        [220, 212, 198, 255],
        [48, 52, 64, 255],
    ))?;
    let tex_gold = pass.register_texture(&build_procedural_checker_texture(
        64,
        16,
        [242, 196, 98, 255],
        [152, 108, 42, 255],
    ))?;

    let materials = vec![
        MaterialDataGpu {
            base_color_factor: [0.85, 0.85, 0.88, 1.0],
            pbr_shading: [0.65, 0.1, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_check, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.96, 0.78, 0.30, 1.0],
            pbr_shading: [0.28, 0.88, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_gold, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.88, 0.36, 0.28, 1.0],
            pbr_shading: [0.55, 0.05, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [0, 1, 2, 0],
            ..Default::default()
        },
        MaterialDataGpu {
            base_color_factor: [0.26, 0.62, 0.94, 1.0],
            pbr_shading: [0.42, 0.25, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [0, 1, 2, 0],
            ..Default::default()
        },
    ];

    let cam_pos = Vec3::new(0.0, 4.0, -11.5);
    let view = core_math::look_at_lh(
        &Vec3::zeros(),
        &(Vec3::new(0.0, 1.4, 2.0) - cam_pos),
        &Vec3::y(),
    );
    let proj = core_math::perspective_lh_reverse_z_vk(640.0 / 360.0, 52.0, 0.2, 160.0);
    let vp = proj * view;
    let inv_vp = mat4_to_cols(&vp.try_inverse().expect("invertible VP"));

    let mut instances = Vec::new();
    let mut draws = Vec::new();
    let mut add = |cur: Vec3, prev: Vec3, sl: MeshArenaSlice, mat_idx: u32| {
        let idx = instances.len() as u32;
        let t_c = Transform::from_position(cur - cam_pos);
        let t_p = Transform::from_position(prev - cam_pos);
        instances.push(InstanceDataGpu {
            camera_relative_model: t_c.to_cols_array_2d(),
            prev_camera_relative_model: t_p.to_cols_array_2d(),
            bounds_center_radius: [cur.x - cam_pos.x, cur.y - cam_pos.y, cur.z - cam_pos.z, 5.0],
            mesh_material_skin: [mat_idx, 0, 0, 1.0_f32.to_bits()],
            draw_cmd_template: [sl.index_count, sl.first_index, sl.vertex_offset as u32, idx],
        });
        draws.push((sl, idx));
    };

    add(
        Vec3::new(0.0, -0.2, 4.0),
        Vec3::new(0.0, -0.2, 4.0),
        mesh_floor,
        0,
    );
    add(
        Vec3::new(0.0, 0.0, -2.5),
        Vec3::new(-0.9, 0.0, -2.5),
        mesh_hero,
        1,
    );
    add(
        Vec3::new(-4.2, 0.0, 1.8),
        Vec3::new(-5.1, 0.0, 1.8),
        mesh_pillar,
        2,
    );
    add(
        Vec3::new(4.2, 0.0, 1.8),
        Vec3::new(3.3, 0.0, 1.8),
        mesh_pillar,
        3,
    );
    add(
        Vec3::new(-2.4, 1.1, 8.5),
        Vec3::new(-2.4, 1.1, 8.5),
        mesh_box,
        1,
    );
    add(
        Vec3::new(2.8, 0.0, 11.5),
        Vec3::new(2.8, 0.0, 11.5),
        mesh_pillar,
        2,
    );
    add(
        Vec3::new(7.5, 0.0, 13.0),
        Vec3::new(7.5, 0.0, 13.0),
        mesh_pillar,
        3,
    );

    let frame = GlobalFrameUniform {
        view_proj_cam_rel: mat4_to_cols(&vp),
        prev_view_proj_cam_rel: mat4_to_cols(&vp),
        view_cam_rel: mat4_to_cols(&view),
        sun_dir_intensity: [0.42, 0.36, 0.83, 1.35],
        camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, 1.5],
        jitter_curr_prev: [0.0; 4],
        wind_dir_strength: [0.8, 1.0, 0.5, 0.1],
        screen_size_inv: [640.0, 360.0, 1.0 / 640.0, 1.0 / 360.0],
    };
    Ok((instances, materials, draws, frame, inv_vp))
}
