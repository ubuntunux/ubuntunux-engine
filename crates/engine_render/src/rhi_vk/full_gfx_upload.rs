//! Per-archetype instance bucketing and indirect draw command upload helpers.

use crate::rhi_vk::arena::MeshArenaSlice;
use crate::rhi_vk::bindless::InstanceDataGpu;
use crate::rhi_vk::full_gfx_config::SurfaceArchetype;
use ash::vk;
use core_ids::AssetGuid;
use core_math::Vec3;
use core_schema::DrawItem;
use std::collections::BTreeMap;

#[allow(clippy::too_many_arguments)]
pub(crate) fn insert_material_instance(
    mat_slots: &mut BTreeMap<AssetGuid, RegisteredMatEntry>,
    mat_list: &mut Vec<crate::rhi_vk::bindless::MaterialDataGpu>,
    tex_slots: &BTreeMap<AssetGuid, u32>,
    guid: AssetGuid,
    mut gpu_mat: crate::rhi_vk::bindless::MaterialDataGpu,
    archetype: SurfaceArchetype,
    tex_slots_0: [Option<AssetGuid>; 4],
    tex_slots_1: [Option<AssetGuid>; 4],
    max_materials: usize,
) {
    for (i, t) in tex_slots_0.iter().enumerate() {
        if let Some(g) = t
            && let Some(&s) = tex_slots.get(g)
        {
            gpu_mat.textures_0[i] = s;
        }
    }
    for (i, t) in tex_slots_1.iter().enumerate() {
        if let Some(g) = t
            && let Some(&s) = tex_slots.get(g)
        {
            gpu_mat.textures_1[i] = s;
        }
    }
    if let Some(entry) = mat_slots.get_mut(&guid) {
        entry.archetype = archetype;
        entry.tex_slots_0 = tex_slots_0;
        entry.tex_slots_1 = tex_slots_1;
        if let Some(m) = mat_list.get_mut(entry.slot as usize) {
            *m = gpu_mat;
        }
    } else if mat_list.len() < max_materials {
        let slot = mat_list.len() as u32;
        mat_list.push(gpu_mat);
        mat_slots.insert(
            guid,
            RegisteredMatEntry {
                slot,
                archetype,
                tex_slots_0,
                tex_slots_1,
            },
        );
    }
}

pub(crate) fn rebind_material_texture_slot(
    mat_slots: &BTreeMap<AssetGuid, RegisteredMatEntry>,
    mat_list: &mut [crate::rhi_vk::bindless::MaterialDataGpu],
    guid: AssetGuid,
    slot: u32,
) {
    for entry in mat_slots.values() {
        if let Some(m) = mat_list.get_mut(entry.slot as usize) {
            for (i, t) in entry.tex_slots_0.iter().enumerate() {
                if *t == Some(guid) {
                    m.textures_0[i] = slot;
                }
            }
            for (i, t) in entry.tex_slots_1.iter().enumerate() {
                if *t == Some(guid) {
                    m.textures_1[i] = slot;
                }
            }
        }
    }
}

pub(crate) struct RegisteredMatEntry {
    pub slot: u32,
    pub archetype: SurfaceArchetype,
    pub tex_slots_0: [Option<AssetGuid>; 4],
    pub tex_slots_1: [Option<AssetGuid>; 4],
}

pub(crate) struct BucketedInstances {
    pub instances: Vec<InstanceDataGpu>,
    pub indirect_cmds: Vec<vk::DrawIndexedIndirectCommand>,
    pub gbuffer_buckets: [(u32, u32); SurfaceArchetype::GBUFFER_COUNT],
    pub water_range: (u32, u32),
    pub translucent_range: (u32, u32),
    pub triangle_count: u64,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_archetype_instances(
    draws: &[DrawItem],
    static_meshes: &BTreeMap<AssetGuid, MeshArenaSlice>,
    skinned_meshes: &BTreeMap<AssetGuid, MeshArenaSlice>,
    mat_slots: &BTreeMap<AssetGuid, RegisteredMatEntry>,
    prev_models: &mut BTreeMap<u64, [[f32; 4]; 4]>,
    fallback_mesh: MeshArenaSlice,
    fallback_mat: u32,
    cam_pos: Vec3,
    max_instances: usize,
) -> BucketedInstances {
    let mut grouped: [Vec<&DrawItem>; 8] = Default::default();
    for draw in draws.iter().take(max_instances) {
        let arch = mat_slots
            .get(&draw.material)
            .map(|e| e.archetype)
            .unwrap_or(SurfaceArchetype::Standard);
        grouped[arch as usize].push(draw);
    }

    let mut instances = Vec::with_capacity(draws.len().min(max_instances));
    let mut indirect_cmds = Vec::with_capacity(draws.len().min(max_instances));
    let mut next_prev = BTreeMap::new();
    let mut triangle_count = 0u64;
    let mut gbuffer_buckets = [(0u32, 0u32); SurfaceArchetype::GBUFFER_COUNT];
    let mut water_range = (0u32, 0u32);
    let mut translucent_range = (0u32, 0u32);

    for (b, items) in grouped.iter().enumerate() {
        let base = instances.len() as u32;
        for draw in items {
            if instances.len() >= max_instances {
                break;
            }
            let is_skinned = b == SurfaceArchetype::Skinned as usize;
            let slice = if is_skinned {
                skinned_meshes
                    .get(&draw.mesh)
                    .copied()
                    .or_else(|| static_meshes.get(&draw.mesh).copied())
                    .unwrap_or(fallback_mesh)
            } else {
                static_meshes
                    .get(&draw.mesh)
                    .copied()
                    .unwrap_or(fallback_mesh)
            };
            let mat_idx = mat_slots
                .get(&draw.material)
                .map(|e| e.slot)
                .unwrap_or(fallback_mat);
            let key = (draw.entity.index as u64) | ((draw.entity.generation as u64) << 32);
            let prev_cr = prev_models
                .get(&key)
                .copied()
                .unwrap_or(draw.camera_relative_matrix);
            next_prev.insert(key, draw.camera_relative_matrix);

            let center = (draw.world_aabb.min + draw.world_aabb.max) * 0.5 - cam_pos;
            let rad = ((draw.world_aabb.max - draw.world_aabb.min).norm() * 0.5).max(0.25);
            let idx = instances.len() as u32;
            let skin_off = draw.skin_offset.unwrap_or(0);
            instances.push(InstanceDataGpu {
                camera_relative_model: draw.camera_relative_matrix,
                prev_camera_relative_model: prev_cr,
                bounds_center_radius: [center.x, center.y, center.z, rad],
                mesh_material_skin: [mat_idx, skin_off, b as u32, 1.0_f32.to_bits()],
                draw_cmd_template: [
                    slice.index_count,
                    slice.first_index,
                    slice.vertex_offset as u32,
                    idx,
                ],
            });
            indirect_cmds.push(vk::DrawIndexedIndirectCommand {
                index_count: slice.index_count,
                instance_count: 1,
                first_index: slice.first_index,
                vertex_offset: slice.vertex_offset,
                first_instance: idx,
            });
            triangle_count += u64::from(slice.index_count / 3);
        }
        let count = (instances.len() as u32) - base;
        if b < SurfaceArchetype::GBUFFER_COUNT {
            gbuffer_buckets[b] = (base, count);
        } else if b == SurfaceArchetype::WaterOcean as usize {
            water_range = (base, count);
        } else {
            translucent_range = (base, count);
        }
    }

    *prev_models = next_prev;
    BucketedInstances {
        instances,
        indirect_cmds,
        gbuffer_buckets,
        water_range,
        translucent_range,
        triangle_count,
    }
}
