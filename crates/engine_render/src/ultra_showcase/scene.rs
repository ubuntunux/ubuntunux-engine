//! Self-contained Way-A `UltraShowcaseScene`: all 6 G-Buffer archetypes, ocean, waterfall,
//! refractive crystals, 16 flickering torch lights, Hi-Z occluder wall + 40 hidden props,
//! PBR/SSGI calibration alcove, 6 camera presets, and Time-of-Day sun arc.

use crate::assets_skinned::CpuSkinnedMeshData;
use crate::passes::{DeferredDecalGpu, GpuParticleState, HudTextLabel, LightDataGpu};
use crate::rhi::{CpuMeshData, RenderError};
use crate::rhi_vk::{FullGraphicsFrameExtras, VkRenderer};
use crate::ultra_showcase::materials::register_showcase_into_renderer;
use crate::ultra_showcase::meshes::{
    build_box_cw, build_cliff_outcrop, build_coastal_terrain, build_crystal_obelisk,
    build_foliage_cluster, build_ocean_grid, build_skinned_sentinel, build_uv_sphere_cw,
    build_waterfall_sheet, evaluate_sentinel_bones, showcase_terrain_height,
};
use crate::ultra_showcase::presets::sun_for_time_of_day;
use crate::ultra_showcase::textures::ShowcaseTextureSet;
use core_ids::{AssetGuid, EntityId};
use core_math::{Aabb, Vec3};
use core_schema::{
    CameraState, DrawItem, EnvironmentFrameState, LookDevPostFxSettings, RenderFramePacket,
};
use nalgebra::{Matrix4, UnitQuaternion, Vector3};
use std::f32::consts::PI;

pub(crate) fn us_guid(tag: &str) -> AssetGuid {
    AssetGuid::from_logical_path(&format!("ultra_showcase/{tag}"))
}

fn mat4_cols_camera_rel(pos: Vec3, rot_y: f32, scale: Vec3, cam_pos: Vec3) -> [[f32; 4]; 4] {
    let rel = pos - cam_pos;
    let rot = UnitQuaternion::from_euler_angles(0.0, rot_y, 0.0).to_homogeneous();
    let s = Matrix4::new_nonuniform_scaling(&Vector3::new(scale.x, scale.y, scale.z));
    let t = Matrix4::new_translation(&Vector3::new(rel.x, rel.y, rel.z));
    let m = t * rot * s;
    [
        [m.m11, m.m21, m.m31, m.m41],
        [m.m12, m.m22, m.m32, m.m42],
        [m.m13, m.m23, m.m33, m.m43],
        [m.m14, m.m24, m.m34, m.m44],
    ]
}

#[derive(Clone)]
struct Placement {
    entity_id: u32,
    mesh: AssetGuid,
    material: AssetGuid,
    pos: Vec3,
    rot_y: f32,
    scale: Vec3,
    radius: f32,
}

pub struct UltraShowcaseScene {
    pub textures: ShowcaseTextureSet,
    pub terrain_mesh: CpuMeshData,
    pub ocean_mesh: CpuMeshData,
    pub waterfall_mesh: CpuMeshData,
    pub cliff_mesh: CpuMeshData,
    pub pillar_mesh: CpuMeshData,
    pub lintel_mesh: CpuMeshData,
    pub wall_mesh: CpuMeshData,
    pub crate_mesh: CpuMeshData,
    pub sphere_mesh: CpuMeshData,
    pub crystal_mesh: CpuMeshData,
    pub foliage_mesh: CpuMeshData,
    pub trunk_mesh: CpuMeshData,
    pub sentinel_mesh: CpuSkinnedMeshData,
    pub dais_mesh: CpuMeshData,
    pub torch_mesh: CpuMeshData,
    placements: Vec<Placement>,
    torch_positions: Vec<Vec3>,
    pub(crate) m_terrain: AssetGuid,
    pub(crate) m_ocean: AssetGuid,
    pub(crate) m_waterfall: AssetGuid,
    pub(crate) m_triplanar: AssetGuid,
    pub(crate) m_stone: AssetGuid,
    pub(crate) m_wood: AssetGuid,
    pub(crate) m_armor: AssetGuid,
    pub(crate) m_bronze: AssetGuid,
    pub(crate) m_face: AssetGuid,
    pub(crate) m_foliage: AssetGuid,
    pub(crate) m_crystal: AssetGuid,
    pub(crate) m_mirror: AssetGuid,
    pub(crate) m_emit_red: AssetGuid,
    pub(crate) m_emit_gold: AssetGuid,
    pub(crate) m_emit_cyan: AssetGuid,
    pub(crate) m_pbr_spheres: [AssetGuid; 10],
    pub(crate) t_guids: [AssetGuid; 13],
}

impl UltraShowcaseScene {
    pub fn generate() -> Self {
        let m_terrain = us_guid("mat_terrain");
        let m_ocean = us_guid("mat_ocean");
        let m_waterfall = us_guid("mat_waterfall");
        let m_triplanar = us_guid("mat_triplanar");
        let m_stone = us_guid("mat_stone");
        let m_wood = us_guid("mat_wood");
        let m_armor = us_guid("mat_armor");
        let m_bronze = us_guid("mat_bronze");
        let m_face = us_guid("mat_face");
        let m_foliage = us_guid("mat_foliage");
        let m_crystal = us_guid("mat_crystal");
        let m_mirror = us_guid("mat_mirror");
        let m_emit_red = us_guid("mat_emit_red");
        let m_emit_gold = us_guid("mat_emit_gold");
        let m_emit_cyan = us_guid("mat_emit_cyan");
        let m_pbr_spheres = std::array::from_fn(|i| us_guid(&format!("pbr_sphere_{i}")));
        let t_guids = [
            us_guid("t_sand"),
            us_guid("t_grass"),
            us_guid("t_soil"),
            us_guid("t_basalt"),
            us_guid("t_ridge"),
            us_guid("t_ashlar"),
            us_guid("t_bark"),
            us_guid("t_armor"),
            us_guid("t_leaf"),
            us_guid("t_skin"),
            us_guid("t_eyes"),
            us_guid("t_mouth"),
            us_guid("t_rune"),
        ];

        let mut placements = Vec::new();
        let mut torch_positions = Vec::new();
        let mut eid = 1u32;
        let mut add =
            |mesh: &str, mat: AssetGuid, pos: Vec3, rot_y: f32, scale: Vec3, radius: f32| {
                placements.push(Placement {
                    entity_id: eid,
                    mesh: us_guid(mesh),
                    material: mat,
                    pos,
                    rot_y,
                    scale,
                    radius,
                });
                eid += 1;
            };

        add(
            "us_m_terrain",
            m_terrain,
            Vec3::zeros(),
            0.0,
            Vec3::new(1.0, 1.0, 1.0),
            110.0,
        );
        add(
            "us_m_ocean",
            m_ocean,
            Vec3::zeros(),
            0.0,
            Vec3::new(1.0, 1.0, 1.0),
            160.0,
        );
        add(
            "us_m_waterfall",
            m_waterfall,
            Vec3::new(-22.0, 0.0, -14.0),
            0.65,
            Vec3::new(1.0, 1.0, 1.0),
            8.0,
        );

        let py = 1.8_f32;
        add(
            "us_m_dais",
            m_stone,
            Vec3::new(0.0, py + 0.35, -2.5),
            0.0,
            Vec3::new(1.0, 1.0, 1.0),
            5.0,
        );
        add(
            "us_m_sentinel",
            m_armor,
            Vec3::new(-0.3, py + 0.7, -2.5),
            0.25,
            Vec3::new(1.0, 1.0, 1.0),
            2.5,
        );
        add(
            "us_m_pillar",
            m_stone,
            Vec3::new(1.45, py + 1.45, -2.0),
            0.0,
            Vec3::new(0.65, 0.24, 0.65),
            1.0,
        );
        add(
            "us_m_sphere",
            m_face,
            Vec3::new(1.45, py + 2.75, -2.0),
            PI * 0.5,
            Vec3::new(1.05, 1.25, 1.0),
            0.8,
        );

        for i in 0..6 {
            let z = 6.5 - i as f32 * 4.2;
            for sx in [-4.8_f32, 4.8_f32] {
                add(
                    "us_m_pillar",
                    m_stone,
                    Vec3::new(sx, py + 3.2, z),
                    0.0,
                    Vec3::new(1.0, 1.0, 1.0),
                    3.6,
                );
                let tp = Vec3::new(sx * 0.76, py + 1.0, z);
                add(
                    "us_m_torch",
                    m_bronze,
                    tp,
                    0.0,
                    Vec3::new(1.0, 1.0, 1.0),
                    1.1,
                );
                torch_positions.push(Vec3::new(tp.x, tp.y + 1.25, tp.z));
            }
            add(
                "us_m_lintel",
                m_stone,
                Vec3::new(0.0, py + 6.6, z),
                0.0,
                Vec3::new(1.95, 1.0, 1.0),
                5.6,
            );
        }
        for tp in [
            Vec3::new(-14.5, py + 1.0, -2.0),
            Vec3::new(-10.5, py + 1.0, -2.0),
            Vec3::new(7.5, py + 1.0, 8.0),
            Vec3::new(-7.5, py + 1.0, 8.0),
        ] {
            add(
                "us_m_torch",
                m_bronze,
                tp,
                0.0,
                Vec3::new(1.0, 1.0, 1.0),
                1.1,
            );
            torch_positions.push(Vec3::new(tp.x, tp.y + 1.25, tp.z));
        }

        let (ax, az) = (-12.5_f32, -4.5_f32);
        add(
            "us_m_wall",
            m_emit_red,
            Vec3::new(ax - 3.9, py + 2.6, az),
            PI * 0.5,
            Vec3::new(0.32, 0.65, 0.3),
            3.0,
        );
        add(
            "us_m_wall",
            m_emit_cyan,
            Vec3::new(ax + 3.9, py + 2.6, az),
            PI * 0.5,
            Vec3::new(0.32, 0.65, 0.3),
            3.0,
        );
        add(
            "us_m_wall",
            m_emit_gold,
            Vec3::new(ax, py + 2.6, az - 2.6),
            0.0,
            Vec3::new(0.45, 0.65, 0.3),
            3.0,
        );
        add(
            "us_m_pillar",
            m_mirror,
            Vec3::new(ax, py + 2.2, az - 1.1),
            0.0,
            Vec3::new(1.5, 0.68, 0.25),
            2.5,
        );
        for row in 0..2 {
            for col in 0..5 {
                let p = Vec3::new(
                    ax - 2.6 + col as f32 * 1.3,
                    py + 1.15 + row as f32 * 1.4,
                    az + 0.8,
                );
                add(
                    "us_m_sphere",
                    m_pbr_spheres[row * 5 + col],
                    p,
                    0.0,
                    Vec3::new(1.0, 1.0, 1.0),
                    0.6,
                );
            }
        }

        for (px, pz, sc, ry) in [
            (-18.0, -16.0, 1.35, 0.4),
            (-26.0, -10.0, 1.55, 1.2),
            (-14.0, -24.0, 1.45, 2.0),
            (22.0, -18.0, 1.2, 0.8),
            (18.0, 4.0, 0.75, 1.7),
        ] {
            let y = showcase_terrain_height(px, pz) + 0.4;
            add(
                "us_m_cliff",
                m_triplanar,
                Vec3::new(px, y, pz),
                ry,
                Vec3::new(sc, sc, sc),
                4.8 * sc,
            );
        }
        for (cx, cz) in [(8.5, 2.5), (11.5, 5.2), (-7.8, 3.2), (-6.2, 11.0)] {
            let y = showcase_terrain_height(cx, cz) - 0.1;
            add(
                "us_m_crystal",
                m_crystal,
                Vec3::new(cx, y, cz),
                cx * 0.3,
                Vec3::new(1.0, 1.0, 1.0),
                4.0,
            );
        }

        for idx in 0..84usize {
            let ang = idx as f32 * 2.399_963;
            let dist = 9.0 + ((idx as f32 * 0.71).sin() * 0.5 + 0.5) * 20.0;
            let (fx, fz) = (ang.cos() * dist, ang.sin() * dist - 4.0);
            if ((fx + 12.5).abs() < 5.2 && (fz + 4.5).abs() < 4.5)
                || (fx.abs() < 5.5 && fz > -12.0 && fz < 9.0)
            {
                continue;
            }
            let fy = showcase_terrain_height(fx, fz);
            if fy < 0.8 {
                continue;
            }
            if idx % 4 == 0 {
                add(
                    "us_m_trunk",
                    m_wood,
                    Vec3::new(fx, fy + 1.4, fz),
                    ang,
                    Vec3::new(1.0, 1.0, 1.0),
                    1.6,
                );
                add(
                    "us_m_foliage",
                    m_foliage,
                    Vec3::new(fx, fy + 2.4, fz),
                    ang,
                    Vec3::new(1.35, 1.25, 1.35),
                    2.5,
                );
            } else {
                add(
                    "us_m_foliage",
                    m_foliage,
                    Vec3::new(fx, fy, fz),
                    ang,
                    Vec3::new(0.55, 0.42, 0.55),
                    0.9,
                );
            }
        }

        let (wx, wz) = (11.0_f32, -18.0_f32);
        let wy = showcase_terrain_height(wx, wz).max(1.8);
        add(
            "us_m_wall",
            m_stone,
            Vec3::new(wx, wy + 4.8, wz),
            0.0,
            Vec3::new(1.0, 1.0, 1.0),
            10.5,
        );
        for row in 0..4 {
            for col in 0..10 {
                let p = Vec3::new(
                    wx - 5.4 + col as f32 * 1.2,
                    wy + 1.4 + (row % 2) as f32 * 1.5,
                    wz - 4.0 - row as f32 * 1.8,
                );
                add(
                    "us_m_crate",
                    m_stone,
                    p,
                    col as f32 * 0.2,
                    Vec3::new(0.9, 0.9, 0.9),
                    1.1,
                );
            }
        }

        Self {
            textures: ShowcaseTextureSet::generate(),
            terrain_mesh: build_coastal_terrain(),
            ocean_mesh: build_ocean_grid(),
            waterfall_mesh: build_waterfall_sheet(4.2, 11.0),
            cliff_mesh: build_cliff_outcrop(4.2, 1.3),
            pillar_mesh: build_box_cw("ultra_pillar", [0.48, 3.2, 0.48], 2.0),
            lintel_mesh: build_box_cw("ultra_lintel", [2.8, 0.42, 0.62], 2.0),
            wall_mesh: build_box_cw("ultra_hiz_wall", [9.0, 5.2, 0.9], 4.0),
            crate_mesh: build_box_cw("ultra_prop_crate", [0.68, 0.68, 0.68], 1.0),
            sphere_mesh: build_uv_sphere_cw("ultra_pbr_sphere", 0.52, 24, 16),
            crystal_mesh: build_crystal_obelisk(0.65, 3.8),
            foliage_mesh: build_foliage_cluster(2.6, 2.8, 3),
            trunk_mesh: build_box_cw("ultra_trunk", [0.22, 1.4, 0.22], 1.0),
            sentinel_mesh: build_skinned_sentinel(),
            dais_mesh: build_box_cw("ultra_dais", [3.6, 0.35, 3.6], 2.0),
            torch_mesh: build_box_cw("ultra_torch", [0.16, 1.0, 0.16], 1.0),
            placements,
            torch_positions,
            m_terrain,
            m_ocean,
            m_waterfall,
            m_triplanar,
            m_stone,
            m_wood,
            m_armor,
            m_bronze,
            m_face,
            m_foliage,
            m_crystal,
            m_mirror,
            m_emit_red,
            m_emit_gold,
            m_emit_cyan,
            m_pbr_spheres,
            t_guids,
        }
    }

    pub fn register_into_renderer(&self, r: &mut VkRenderer) -> Result<(), RenderError> {
        register_showcase_into_renderer(self, r)
    }

    pub fn build_frame(
        &self,
        camera: CameraState,
        time_sec: f32,
        tod_hours: f32,
        hud_title: String,
        hud_subline: String,
        extra_hud_labels: Vec<HudTextLabel>,
    ) -> (RenderFramePacket, FullGraphicsFrameExtras) {
        let (sun_dir, sun_intensity) = sun_for_time_of_day(tod_hours);
        let cam_pos = camera.position;
        let sentinel_mesh_id = us_guid("us_m_sentinel");
        let opaque_draws: Vec<DrawItem> = self
            .placements
            .iter()
            .map(|p| {
                let wm = mat4_cols_camera_rel(p.pos, p.rot_y, p.scale, Vec3::zeros());
                let rel = mat4_cols_camera_rel(p.pos, p.rot_y, p.scale, cam_pos);
                let r = Vec3::new(p.radius, p.radius, p.radius);
                let is_skinned = p.mesh == sentinel_mesh_id;
                DrawItem {
                    entity: EntityId::new(p.entity_id, 1),
                    mesh: p.mesh,
                    material: p.material,
                    world_matrix: wm,
                    prev_world_matrix: wm,
                    camera_relative_matrix: rel,
                    prev_camera_relative_matrix: rel,
                    world_aabb: Aabb::new(p.pos - r, p.pos + r),
                    skin_offset: is_skinned.then_some(0),
                    skin_count: if is_skinned { 12 } else { 0 },
                }
            })
            .collect();

        let lights: Vec<LightDataGpu> = self
            .torch_positions
            .iter()
            .enumerate()
            .map(|(i, tp)| {
                let flick = 0.88 + 0.14 * (time_sec * 7.5 + i as f32 * 1.9).sin();
                LightDataGpu {
                    position_radius: [tp.x - cam_pos.x, tp.y - cam_pos.y, tp.z - cam_pos.z, 11.5],
                    color_intensity: [1.0, 0.56, 0.22, 7.5 * flick],
                    dir_type: [0.0, -1.0, 0.0, 0.0],
                }
            })
            .collect();

        let decals = vec![DeferredDecalGpu::axis_aligned(
            [-0.3 - cam_pos.x, 2.5 - cam_pos.y, -2.5 - cam_pos.z],
            [2.6, 1.2, 2.6],
            [1.0, 0.80, 0.28],
            0.72,
            0.35,
            0.4,
            0,
            0.4,
        )];
        let particle_bursts = self
            .torch_positions
            .iter()
            .take(4)
            .enumerate()
            .map(|(i, tp)| GpuParticleState {
                pos_life: [tp.x, tp.y + 0.1, tp.z, 0.65],
                vel_age: [((time_sec * 3.0 + i as f32).sin()) * 0.25, 1.4, 0.0, 0.0],
                color_start: [1.0, 0.72, 0.24, 1.0],
                color_end: [1.0, 0.18, 0.04, 0.0],
                size_flags: [0.16, 0.04, 0.0, 1.0],
            })
            .collect();

        let packet = RenderFramePacket {
            tick: (time_sec * 60.0) as u64,
            alpha: 0.0,
            camera,
            environment: EnvironmentFrameState {
                time_of_day_hours: tod_hours,
                sun_direction: sun_dir,
                sun_intensity,
                fog_density: 0.0020,
                ocean_enabled: true,
                sea_level_y: 0.0,
                ..EnvironmentFrameState::default()
            },
            opaque_draws,
            transparent_draws: Vec::new(),
            skin_matrices: evaluate_sentinel_bones(time_sec),
            ui_primitives: Vec::new(),
            debug_primitives: Vec::new(),
            sprites_2d: Vec::new(),
            tile_chunks_2d: Vec::new(),
            lookdev: LookDevPostFxSettings::default(),
            halton_jitter_px: [0.0, 0.0],
        };
        let extras = FullGraphicsFrameExtras {
            decals,
            lights,
            hud_title,
            hud_subline,
            extra_hud_labels,
            custom_ribbon_verts: Vec::new(),
            particle_bursts,
            debug_wires: Vec::new(),
            styled_ui_quads: Vec::new(),
            time_sec,
        };
        (packet, extras)
    }

    pub fn placements_len(&self) -> usize {
        self.placements.len()
    }
}
