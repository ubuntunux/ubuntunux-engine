//! 3D Clustered Light Culling GPU resources (`16 × 9 × 24` = 3,456 clusters, up to 256 lights).

use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::GpuBuffer;
use crate::rhi_vk::ss_gi_pass::{ComputeStage, write_ssbo, write_ubo};
use crate::rhi_vk::transfer::cmd_buffer_barrier2;
use ash::vk;

pub(crate) const CLUSTER_X: u32 = 16;
pub(crate) const CLUSTER_Y: u32 = 9;
pub(crate) const CLUSTER_Z: u32 = 24;
pub(crate) const CLUSTER_COUNT: usize = (CLUSTER_X * CLUSTER_Y * CLUSTER_Z) as usize;
pub(crate) const MAX_LIGHTS_PER_CLUSTER: usize = 64;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct ClusterUniformGpu {
    pub view_cam_rel: [[f32; 4]; 4],
    pub inv_proj: [[f32; 4]; 4],
    pub screen_z_cfg: [f32; 4], // w, h, near, far
    pub counts: [u32; 4],       // light_count, pad...
}
const _: () = assert!(std::mem::size_of::<ClusterUniformGpu>() == 160);

pub(crate) struct ClusteredLightsGpu {
    pool: vk::DescriptorPool,
    pub ubo: GpuBuffer,
    pub counts_ssbo: GpuBuffer,
    pub indices_ssbo: GpuBuffer,
    pub stage: ComputeStage,
}

impl ClusteredLightsGpu {
    #[allow(unsafe_code)]
    pub(crate) fn create(
        ctx: &VkContext,
        light_ssbo: vk::Buffer,
        cluster_cull_spv: &[u32],
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        use vk::DescriptorType as DT;
        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: DT::UNIFORM_BUFFER,
                            descriptor_count: 1,
                        },
                        vk::DescriptorPoolSize {
                            ty: DT::STORAGE_BUFFER,
                            descriptor_count: 3,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let dev_local = vk::MemoryPropertyFlags::DEVICE_LOCAL;
        let ubo = GpuBuffer::create(
            ctx,
            std::mem::size_of::<ClusterUniformGpu>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            host,
        )?;
        let counts_ssbo = GpuBuffer::create(
            ctx,
            (CLUSTER_COUNT * 4) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            dev_local,
        )?;
        let indices_ssbo = GpuBuffer::create(
            ctx,
            (CLUSTER_COUNT * MAX_LIGHTS_PER_CLUSTER * 4) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            dev_local,
        )?;

        let stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::UNIFORM_BUFFER),
                (1, DT::STORAGE_BUFFER),
                (2, DT::STORAGE_BUFFER),
                (3, DT::STORAGE_BUFFER),
            ],
            0,
            cluster_cull_spv,
            "main",
        )?;
        write_ubo(dev, stage.desc_set, 0, ubo.buffer);
        write_ssbo(dev, stage.desc_set, 1, light_ssbo);
        write_ssbo(dev, stage.desc_set, 2, counts_ssbo.buffer);
        write_ssbo(dev, stage.desc_set, 3, indices_ssbo.buffer);

        Ok(Self {
            pool,
            ubo,
            counts_ssbo,
            indices_ssbo,
            stage,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn record_cull(&self, d: &ash::Device, cmd: vk::CommandBuffer) {
        unsafe {
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.stage.pipeline);
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.stage.pipe_layout,
                0,
                &[self.stage.desc_set],
                &[],
            );
            d.cmd_dispatch(
                cmd,
                CLUSTER_X.div_ceil(4),
                CLUSTER_Y.div_ceil(4),
                CLUSTER_Z.div_ceil(4),
            );
        }
        cmd_buffer_barrier2(
            d,
            cmd,
            self.counts_ssbo.buffer,
            0,
            vk::WHOLE_SIZE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
        );
        cmd_buffer_barrier2(
            d,
            cmd,
            self.indices_ssbo.buffer,
            0,
            vk::WHOLE_SIZE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
        );
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, d: &ash::Device) {
        self.stage.destroy(d);
        self.indices_ssbo.destroy(d);
        self.counts_ssbo.destroy(d);
        self.ubo.destroy(d);
        unsafe {
            d.destroy_descriptor_pool(self.pool, None);
        }
    }
}
