//! Unified device-local mega vertex/index arena for `SkinnedVertex` meshes (`72B`/vert).

use crate::assets_skinned::CpuSkinnedMeshData;
use crate::rhi::RenderError;
use crate::rhi_vk::arena::MeshArenaSlice;
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::GpuBuffer;
use ash::vk;

const SKINNED_VERTEX_BYTES: usize = std::mem::size_of::<crate::assets_skinned::SkinnedVertex>();
const _: () = assert!(SKINNED_VERTEX_BYTES == 72);

/// Mega device-local vertex/index arena supporting Indirect Draws across skinned meshes.
pub struct SkinnedGeometryArena {
    pub vertex_buffer: GpuBuffer,
    pub index_buffer: GpuBuffer,
    vertex_cursor: usize,
    index_cursor: usize,
    max_vertices: usize,
    max_indices: usize,
}

impl SkinnedGeometryArena {
    pub fn create(
        ctx: &VkContext,
        max_vertices: usize,
        max_indices: usize,
    ) -> Result<Self, RenderError> {
        let vb_bytes = (max_vertices.max(1) * SKINNED_VERTEX_BYTES) as u64;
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
        mesh: &CpuSkinnedMeshData,
    ) -> Result<MeshArenaSlice, RenderError> {
        if self.vertex_cursor + mesh.vertices.len() > self.max_vertices
            || self.index_cursor + mesh.indices.len() > self.max_indices
        {
            return Err(RenderError::Vulkan(
                "SkinnedGeometryArena capacity exceeded".to_owned(),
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

        let vb_dst_off = (self.vertex_cursor * SKINNED_VERTEX_BYTES) as u64;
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
