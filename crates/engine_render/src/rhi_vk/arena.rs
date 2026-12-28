//! Unified device-local mega vertex/index buffer arena (`Phase 7-B`, `ADR-008`).

use crate::rhi::{CpuMeshData, RenderError, StaticVertex};
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::resources::GpuBuffer;
use ash::vk;
use core_math::Aabb;
use std::ffi::CString;

/// Slice descriptor locating a mesh inside the unified `GeometryArena`.
#[derive(Clone, Copy, Debug)]
pub struct MeshArenaSlice {
    pub vertex_offset: i32,
    pub first_index: u32,
    pub index_count: u32,
    pub local_aabb: Aabb,
}

/// Mega device-local vertex/index arena allowing a single Indirect Draw across heterogeneous meshes.
pub struct GeometryArena {
    pub vertex_buffer: GpuBuffer,
    pub index_buffer: GpuBuffer,
    vertex_cursor: usize,
    index_cursor: usize,
    max_vertices: usize,
    max_indices: usize,
}

impl GeometryArena {
    pub fn create(
        ctx: &VkContext,
        max_vertices: usize,
        max_indices: usize,
    ) -> Result<Self, RenderError> {
        let vb_bytes = (max_vertices.max(1) * StaticVertex::BYTE_SIZE) as u64;
        let ib_bytes = (max_indices.max(1) * std::mem::size_of::<u32>()) as u64;
        let vertex_buffer = GpuBuffer::create(
            ctx,
            vb_bytes,
            vk::BufferUsageFlags::VERTEX_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        let index_buffer = GpuBuffer::create(
            ctx,
            ib_bytes,
            vk::BufferUsageFlags::INDEX_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        Ok(Self {
            vertex_buffer,
            index_buffer,
            vertex_cursor: 0,
            index_cursor: 0,
            max_vertices,
            max_indices,
        })
    }

    #[allow(unsafe_code)]
    pub fn append_mesh(
        &mut self,
        ctx: &VkContext,
        mesh: &CpuMeshData,
    ) -> Result<MeshArenaSlice, RenderError> {
        if self.vertex_cursor + mesh.vertices.len() > self.max_vertices
            || self.index_cursor + mesh.indices.len() > self.max_indices
        {
            return Err(RenderError::Vulkan(
                "GeometryArena capacity exceeded".to_owned(),
            ));
        }
        let vb_bytes = as_pod_bytes(&mesh.vertices);
        let ib_bytes = as_pod_bytes(&mesh.indices);
        let host_props =
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let mut vb_stage = GpuBuffer::create(
            ctx,
            vb_bytes.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            host_props,
        )?;
        vb_stage.write_bytes(&ctx.device, vb_bytes)?;
        let mut ib_stage = GpuBuffer::create(
            ctx,
            ib_bytes.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            host_props,
        )?;
        ib_stage.write_bytes(&ctx.device, ib_bytes)?;

        let vb_dst_off = (self.vertex_cursor * StaticVertex::BYTE_SIZE) as u64;
        let ib_dst_off = (self.index_cursor * std::mem::size_of::<u32>()) as u64;
        let res = ctx.submit_one_shot(|dev, cmd| unsafe {
            dev.cmd_copy_buffer(
                cmd,
                vb_stage.buffer,
                self.vertex_buffer.buffer,
                &[vk::BufferCopy {
                    src_offset: 0,
                    dst_offset: vb_dst_off,
                    size: vb_bytes.len() as u64,
                }],
            );
            dev.cmd_copy_buffer(
                cmd,
                ib_stage.buffer,
                self.index_buffer.buffer,
                &[vk::BufferCopy {
                    src_offset: 0,
                    dst_offset: ib_dst_off,
                    size: ib_bytes.len() as u64,
                }],
            );
        });
        vb_stage.destroy(&ctx.device);
        ib_stage.destroy(&ctx.device);
        res?;

        let slice = MeshArenaSlice {
            vertex_offset: self.vertex_cursor as i32,
            first_index: self.index_cursor as u32,
            index_count: mesh.indices.len() as u32,
            local_aabb: mesh.local_aabb,
        };
        self.vertex_cursor += mesh.vertices.len();
        self.index_cursor += mesh.indices.len();
        Ok(slice)
    }

    pub fn destroy(&mut self, device: &ash::Device) {
        self.vertex_buffer.destroy(device);
        self.index_buffer.destroy(device);
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct MinZPushConstants {
    pub(crate) src_width: u32,
    pub(crate) src_height: u32,
    pub(crate) dst_width: u32,
    pub(crate) dst_height: u32,
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct CullPushConstants {
    pub(crate) instance_count: u32,
    pub(crate) hiz_width: u32,
    pub(crate) hiz_height: u32,
    pub(crate) near_plane: f32,
    pub(crate) frustum_planes: [[f32; 4]; 6],
}
const _: () = assert!(std::mem::size_of::<CullPushConstants>() == 112);

#[allow(unsafe_code)]
pub(crate) fn create_compute_pipe(
    dev: &ash::Device,
    set_layout: vk::DescriptorSetLayout,
    push_bytes: u32,
    spv: &[u32],
    entry: &str,
) -> Result<(vk::PipelineLayout, vk::Pipeline), RenderError> {
    let push_range = [vk::PushConstantRange::default()
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .offset(0)
        .size(push_bytes)];
    let layout = unsafe {
        dev.create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&[set_layout])
                .push_constant_ranges(&push_range),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let module = create_shader_module(dev, spv)?;
    let entry_c = CString::new(entry).map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let stage = vk::PipelineShaderStageCreateInfo::default()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(module)
        .name(&entry_c);
    let res = unsafe {
        dev.create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::default()
                .stage(stage)
                .layout(layout)],
            None,
        )
    };
    unsafe { dev.destroy_shader_module(module, None) };
    let pipe = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];
    Ok((layout, pipe))
}
