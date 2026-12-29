//! GPU asset/material registration for `UltraShowcaseScene` (all 6 G-Buffer archetypes + water + refractive).

use crate::rhi::RenderError;
use crate::rhi_vk::{
    MaterialDataGpu, SHADING_DEFAULT_LIT, SHADING_UNLIT, SurfaceArchetype, VkRenderer,
};
use crate::ultra_showcase::scene::{UltraShowcaseScene, us_guid};

pub(crate) fn register_showcase_into_renderer(
    s: &UltraShowcaseScene,
    r: &mut VkRenderer,
) -> Result<(), RenderError> {
    let texs = [
        &s.textures.sand,
        &s.textures.grass,
        &s.textures.soil,
        &s.textures.basalt_cliff,
        &s.textures.alpine_ridge,
        &s.textures.ashlar_stone,
        &s.textures.wood_bark,
        &s.textures.armor_metal,
        &s.textures.leaf_cutout,
        &s.textures.skin_base,
        &s.textures.face_eyes,
        &s.textures.face_mouth,
        &s.textures.rune_decal,
    ];
    for (g, t) in s.t_guids.iter().zip(texs) {
        r.register_texture(*g, t)?;
    }
    for (tag, mesh) in [
        ("us_m_terrain", &s.terrain_mesh),
        ("us_m_ocean", &s.ocean_mesh),
        ("us_m_waterfall", &s.waterfall_mesh),
        ("us_m_cliff", &s.cliff_mesh),
        ("us_m_pillar", &s.pillar_mesh),
        ("us_m_lintel", &s.lintel_mesh),
        ("us_m_wall", &s.wall_mesh),
        ("us_m_crate", &s.crate_mesh),
        ("us_m_sphere", &s.sphere_mesh),
        ("us_m_crystal", &s.crystal_mesh),
        ("us_m_foliage", &s.foliage_mesh),
        ("us_m_trunk", &s.trunk_mesh),
        ("us_m_dais", &s.dais_mesh),
        ("us_m_torch", &s.torch_mesh),
    ] {
        r.register_mesh(us_guid(tag), mesh)?;
    }
    r.register_skinned_mesh(us_guid("us_m_sentinel"), &s.sentinel_mesh)?;

    let slot = |i: usize| r.resolve_bindless_texture_slot(s.t_guids[i]);
    let (s_sand, s_grass, s_soil, s_basalt, s_ridge) =
        (slot(0), slot(1), slot(2), slot(3), slot(4));
    let (s_stone, s_bark, s_armor, s_leaf) = (slot(5), slot(6), slot(7), slot(8));
    let (s_skin, s_eyes, s_mouth) = (slot(9), slot(10), slot(11));

    r.register_material_ex(
        s.m_terrain,
        MaterialDataGpu {
            textures_0: [s_sand, 1, 2, 0],
            textures_1: [s_grass, s_soil, s_basalt, s_ridge],
            pbr_shading: [0.85, 0.0, 1.0, SHADING_DEFAULT_LIT],
            surface_params_0: [0.0, 0.0, 0.14, 0.0],
            ..Default::default()
        },
        SurfaceArchetype::LandscapeCdlod,
        Some(s.t_guids[0]),
    );
    r.register_material_ex(
        s.m_ocean,
        MaterialDataGpu {
            base_color_factor: [0.18, 0.56, 0.72, 0.92],
            surface_params_0: [1.0, 0.0, 0.65, 1.0],
            surface_params_1: [0.0, 0.0, 1.0, 1.0],
            ..Default::default()
        },
        SurfaceArchetype::WaterOcean,
        None,
    );
    r.register_material_ex(
        s.m_waterfall,
        MaterialDataGpu {
            base_color_factor: [0.55, 0.82, 0.96, 0.85],
            surface_params_0: [1.4, 1.0, 0.35, 1.0],
            surface_params_1: [0.0, 0.0, 1.0, 1.0],
            ..Default::default()
        },
        SurfaceArchetype::WaterOcean,
        None,
    );
    r.register_material_ex(
        s.m_triplanar,
        MaterialDataGpu {
            textures_0: [s_basalt, 1, 2, 0],
            textures_1: [s_grass, 0, 0, 0],
            pbr_shading: [0.82, 0.04, 1.0, SHADING_DEFAULT_LIT],
            surface_params_0: [0.18, 0.0, 0.0, 0.0],
            ..Default::default()
        },
        SurfaceArchetype::Triplanar,
        Some(s.t_guids[3]),
    );
    r.register_material_ex(
        s.m_stone,
        MaterialDataGpu {
            textures_0: [s_stone, 1, 2, 0],
            pbr_shading: [0.76, 0.05, 1.0, SHADING_DEFAULT_LIT],
            ..Default::default()
        },
        SurfaceArchetype::Standard,
        Some(s.t_guids[5]),
    );
    r.register_material_ex(
        s.m_wood,
        MaterialDataGpu {
            textures_0: [s_bark, 1, 2, 0],
            pbr_shading: [0.88, 0.0, 1.0, SHADING_DEFAULT_LIT],
            ..Default::default()
        },
        SurfaceArchetype::Standard,
        Some(s.t_guids[6]),
    );
    r.register_material_ex(
        s.m_armor,
        MaterialDataGpu {
            textures_0: [s_armor, 1, 2, 0],
            pbr_shading: [0.30, 0.88, 1.0, SHADING_DEFAULT_LIT],
            ..Default::default()
        },
        SurfaceArchetype::Skinned,
        Some(s.t_guids[7]),
    );
    r.register_material_ex(
        s.m_bronze,
        MaterialDataGpu {
            textures_0: [s_armor, 1, 2, 0],
            pbr_shading: [0.28, 0.90, 1.0, SHADING_DEFAULT_LIT],
            ..Default::default()
        },
        SurfaceArchetype::Standard,
        Some(s.t_guids[7]),
    );
    r.register_material_ex(
        s.m_face,
        MaterialDataGpu {
            textures_0: [s_skin, 1, 2, s_eyes],
            textures_1: [s_mouth, 0, 0, 0],
            pbr_shading: [0.48, 0.0, 1.0, 1.0],
            surface_params_0: [0.0, 0.0, 1.0, 1.0],
            surface_params_1: [0.0, 0.0, 1.0, 1.0],
            ..Default::default()
        },
        SurfaceArchetype::CharacterFace,
        Some(s.t_guids[9]),
    );
    r.register_material_ex(
        s.m_foliage,
        MaterialDataGpu {
            textures_0: [s_leaf, 1, 2, 0],
            pbr_shading: [0.58, 0.0, 1.0, 2.0],
            surface_params_0: [0.42, 0.0, 0.0, 0.0],
            ..Default::default()
        },
        SurfaceArchetype::FoliageWind,
        Some(s.t_guids[8]),
    );
    r.register_material_ex(
        s.m_crystal,
        MaterialDataGpu {
            base_color_factor: [0.45, 0.88, 1.0, 0.82],
            emissive_factor_intensity: [0.16, 0.55, 0.95, 0.65],
            surface_params_1: [1.0, 0.0, 1.0, 1.0],
            ..Default::default()
        },
        SurfaceArchetype::TranslucentRefractive,
        None,
    );
    r.register_material_ex(
        s.m_mirror,
        MaterialDataGpu {
            base_color_factor: [0.92, 0.94, 0.98, 1.0],
            pbr_shading: [0.05, 1.0, 1.0, SHADING_DEFAULT_LIT],
            ..Default::default()
        },
        SurfaceArchetype::Standard,
        None,
    );
    for (g, col) in [
        (s.m_emit_red, [1.0, 0.18, 0.12]),
        (s.m_emit_gold, [1.0, 0.72, 0.18]),
        (s.m_emit_cyan, [0.16, 0.90, 1.0]),
    ] {
        r.register_material_ex(
            g,
            MaterialDataGpu {
                base_color_factor: [col[0], col[1], col[2], 1.0],
                emissive_factor_intensity: [col[0], col[1], col[2], 2.2],
                pbr_shading: [0.4, 0.0, 1.0, SHADING_UNLIT],
                ..Default::default()
            },
            SurfaceArchetype::Standard,
            None,
        );
    }
    for (i, g) in s.m_pbr_spheres.iter().enumerate() {
        let rough = 0.06 + ((i % 5) as f32) * 0.22;
        let metal = if i >= 5 { 1.0 } else { 0.0 };
        let col = if i >= 5 {
            [0.95, 0.80, 0.52, 1.0]
        } else {
            [0.78, 0.22, 0.20, 1.0]
        };
        r.register_material_ex(
            *g,
            MaterialDataGpu {
                base_color_factor: col,
                pbr_shading: [rough, metal, 1.0, SHADING_DEFAULT_LIT],
                ..Default::default()
            },
            SurfaceArchetype::Standard,
            None,
        );
    }
    Ok(())
}
