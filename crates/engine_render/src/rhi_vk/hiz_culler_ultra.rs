//! Multi-mip Reversed-Z `Hi-Z` pyramid + 2-Pass per-archetype GPU-driven Indirect Culler.

use crate::rhi::RenderError;
use crate::rhi_vk::arena::{MinZPushConstants, create_compute_pipe};
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::full_gfx_config::SurfaceArchetype;
use crate::rhi_vk::hiz_culler_setup::{
    clear_hiz_pyramid_once, create_hiz_mip_views, make_desc_set_pool,
};
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::transfer::{cmd_buffer_barrier2, cmd_image_barrier2_ex};
use ash::vk;

const BUCKET_COUNT: usize = SurfaceArchetype::GBUFFER_COUNT;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct CullUniformUltra {
    pub prev_view_proj: [[f32; 4]; 4],
    pub curr_view_proj: [[f32; 4]; 4],
    pub frustum_planes: [[f32; 4]; 6],
    pub hiz_dims: [u32; 4], // w, h, max_mip, enable_hiz
    pub z_cfg: [f32; 4],    // near_plane, pad, pad, pad
}
const _: () = assert!(std::mem::size_of::<CullUniformUltra>() == 256);

#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct CullBucketPc {
    base_instance: u32,
    instance_count: u32,
    cmd_offset: u32,
    bucket_and_pass: u32,
}
const _: () = assert!(std::mem::size_of::<CullBucketPc>() == 16);

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HiZCounterSnapshot {
    pub visible_count: u32,
    pub culled_count: u32,
    pub pass2_recovered: u32,
}

/// Full mip-chain Reversed-Z Hi-Z pyramid with 2-Pass indirect compaction per archetype bucket.
pub(crate) struct HiZCullerUltra {
    minz_set_layout: vk::DescriptorSetLayout,
    minz_pool: vk::DescriptorPool,
    minz_sets: Vec<vk::DescriptorSet>,
    minz_layout: vk::PipelineLayout,
    minz_pipeline: vk::Pipeline,
    cull_set_layout: vk::DescriptorSetLayout,
    cull_pool: vk::DescriptorPool,
    cull_set_pass1: vk::DescriptorSet,
    cull_set_pass2: vk::DescriptorSet,
    cull_layout: vk::PipelineLayout,
    cull_pipeline: vk::Pipeline,
    hiz_sampler: vk::Sampler,
    pub hiz_pyramid: GpuImage,
    mip_views: Vec<vk::ImageView>,
    pub mip_levels: u32,
    pub hiz_w: u32,
    pub hiz_h: u32,
    pub cull_ubo: GpuBuffer,
    pub indirect_pass1: GpuBuffer,
    pub indirect_pass2: GpuBuffer,
    pub counter_buf: GpuBuffer,
    pub counter_readback: GpuBuffer,
    pub rejected_buf: GpuBuffer,
    pub max_instances: usize,
    pub draw_indirect_count_supported: bool,
    pub hiz_initialized: bool,
}

impl HiZCullerUltra {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create(
        ctx: &VkContext,
        int_w: u32,
        int_h: u32,
        max_instances: usize,
        minz_spv: &[u32],
        cull_spv: &[u32],
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let max_instances = max_instances.max(64);
        let hw = (int_w / 2).max(1);
        let hh = (int_h / 2).max(1);
        let mip_levels = (hw.max(hh).ilog2() + 1).clamp(1, 10);

        let hiz_pyramid = GpuImage::create_2d(
            ctx,
            hw,
            hh,
            mip_levels,
            vk::Format::R32_SFLOAT,
            vk::ImageUsageFlags::STORAGE
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;
        let (mip_views, hiz_sampler) = create_hiz_mip_views(dev, &hiz_pyramid, mip_levels)?;

        use vk::DescriptorType as DT;
        let (minz_set_layout, minz_pool, minz_sets) = make_desc_set_pool(
            dev,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            mip_levels,
        )?;
        let (minz_layout, minz_pipeline) = create_compute_pipe(
            dev,
            minz_set_layout,
            std::mem::size_of::<MinZPushConstants>() as u32,
            minz_spv,
            "main",
        )?;
        let (cull_set_layout, cull_pool, cull_sets) = make_desc_set_pool(
            dev,
            &[
                (0, DT::STORAGE_BUFFER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::STORAGE_BUFFER),
                (3, DT::STORAGE_BUFFER),
                (4, DT::UNIFORM_BUFFER),
                (5, DT::STORAGE_BUFFER),
            ],
            2,
        )?;
        let cull_set_pass1 = cull_sets[0];
        let cull_set_pass2 = cull_sets[1];
        let (cull_layout, cull_pipeline) = create_compute_pipe(
            dev,
            cull_set_layout,
            std::mem::size_of::<CullBucketPc>() as u32,
            cull_spv,
            "main",
        )?;

        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let dev_local = vk::MemoryPropertyFlags::DEVICE_LOCAL;
        let cull_ubo = GpuBuffer::create(
            ctx,
            std::mem::size_of::<CullUniformUltra>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            host,
        )?;
        let ind_bytes =
            (max_instances * std::mem::size_of::<vk::DrawIndexedIndirectCommand>()) as u64;
        let ind_u = vk::BufferUsageFlags::STORAGE_BUFFER
            | vk::BufferUsageFlags::INDIRECT_BUFFER
            | vk::BufferUsageFlags::TRANSFER_DST;
        let indirect_pass1 = GpuBuffer::create(ctx, ind_bytes, ind_u, dev_local)?;
        let indirect_pass2 = GpuBuffer::create(ctx, ind_bytes, ind_u, dev_local)?;
        let counter_buf = GpuBuffer::create(
            ctx,
            64,
            ind_u | vk::BufferUsageFlags::TRANSFER_SRC,
            dev_local,
        )?;
        let counter_readback =
            GpuBuffer::create(ctx, 64, vk::BufferUsageFlags::TRANSFER_DST, host)?;
        let rejected_buf = GpuBuffer::create(
            ctx,
            (max_instances * 4) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            dev_local,
        )?;
        clear_hiz_pyramid_once(ctx, hiz_pyramid.image, mip_levels)?;

        Ok(Self {
            minz_set_layout,
            minz_pool,
            minz_sets,
            minz_layout,
            minz_pipeline,
            cull_set_layout,
            cull_pool,
            cull_set_pass1,
            cull_set_pass2,
            cull_layout,
            cull_pipeline,
            hiz_sampler,
            hiz_pyramid,
            mip_views,
            mip_levels,
            hiz_w: hw,
            hiz_h: hh,
            cull_ubo,
            indirect_pass1,
            indirect_pass2,
            counter_buf,
            counter_readback,
            rejected_buf,
            max_instances,
            draw_indirect_count_supported: ctx.draw_indirect_count_supported,
            hiz_initialized: false,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn bind_static_descriptors(
        &self,
        d: &ash::Device,
        instance_buf: vk::Buffer,
        depth_view: vk::ImageView,
    ) {
        for m in 0..self.mip_levels as usize {
            let src_view = if m == 0 {
                depth_view
            } else {
                self.mip_views[m - 1]
            };
            let img_src = [vk::DescriptorImageInfo::default()
                .sampler(self.hiz_sampler)
                .image_view(src_view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let img_dst = [vk::DescriptorImageInfo::default()
                .image_view(self.mip_views[m])
                .image_layout(vk::ImageLayout::GENERAL)];
            unsafe {
                d.update_descriptor_sets(
                    &[
                        vk::WriteDescriptorSet::default()
                            .dst_set(self.minz_sets[m])
                            .dst_binding(0)
                            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                            .image_info(&img_src),
                        vk::WriteDescriptorSet::default()
                            .dst_set(self.minz_sets[m])
                            .dst_binding(1)
                            .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                            .image_info(&img_dst),
                    ],
                    &[],
                );
            }
        }
        self.write_cull_set(
            d,
            self.cull_set_pass1,
            instance_buf,
            self.indirect_pass1.buffer,
        );
        self.write_cull_set(
            d,
            self.cull_set_pass2,
            instance_buf,
            self.indirect_pass2.buffer,
        );
    }

    #[allow(unsafe_code)]
    fn write_cull_set(
        &self,
        d: &ash::Device,
        dst_set: vk::DescriptorSet,
        instance_buf: vk::Buffer,
        indirect_buf: vk::Buffer,
    ) {
        let bi = |buf| {
            [vk::DescriptorBufferInfo::default()
                .buffer(buf)
                .offset(0)
                .range(vk::WHOLE_SIZE)]
        };
        let b_inst = bi(instance_buf);
        let b_ind = bi(indirect_buf);
        let b_cnt = bi(self.counter_buf.buffer);
        let b_ubo = bi(self.cull_ubo.buffer);
        let b_rej = bi(self.rejected_buf.buffer);
        let i_hiz = [vk::DescriptorImageInfo::default()
            .sampler(self.hiz_sampler)
            .image_view(self.hiz_pyramid.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        unsafe {
            d.update_descriptor_sets(
                &[
                    vk::WriteDescriptorSet::default()
                        .dst_set(dst_set)
                        .dst_binding(0)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&b_inst),
                    vk::WriteDescriptorSet::default()
                        .dst_set(dst_set)
                        .dst_binding(1)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .image_info(&i_hiz),
                    vk::WriteDescriptorSet::default()
                        .dst_set(dst_set)
                        .dst_binding(2)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&b_ind),
                    vk::WriteDescriptorSet::default()
                        .dst_set(dst_set)
                        .dst_binding(3)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&b_cnt),
                    vk::WriteDescriptorSet::default()
                        .dst_set(dst_set)
                        .dst_binding(4)
                        .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                        .buffer_info(&b_ubo),
                    vk::WriteDescriptorSet::default()
                        .dst_set(dst_set)
                        .dst_binding(5)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&b_rej),
                ],
                &[],
            );
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn record_cull_pass1(
        &self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        buckets: &[(u32, u32); BUCKET_COUNT],
    ) {
        unsafe { d.cmd_fill_buffer(cmd, self.counter_buf.buffer, 0, 64, 0) };
        cmd_buffer_barrier2(
            d,
            cmd,
            self.counter_buf.buffer,
            0,
            vk::WHOLE_SIZE,
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE,
        );
        unsafe {
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.cull_pipeline);
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.cull_layout,
                0,
                &[self.cull_set_pass1],
                &[],
            );
            for (b, &(base, count)) in buckets.iter().enumerate() {
                if count == 0 {
                    continue;
                }
                let pc = CullBucketPc {
                    base_instance: base,
                    instance_count: count,
                    cmd_offset: base,
                    bucket_and_pass: b as u32,
                };
                d.cmd_push_constants(
                    cmd,
                    self.cull_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    as_pod_bytes(std::slice::from_ref(&pc)),
                );
                d.cmd_dispatch(cmd, count.div_ceil(64), 1, 1);
            }
        }
        self.barrier_indirect_ready(d, cmd, self.indirect_pass1.buffer);
    }

    #[allow(unsafe_code)]
    pub(crate) fn record_cull_pass2(
        &self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        buckets: &[(u32, u32); BUCKET_COUNT],
        total_instances: u32,
    ) {
        unsafe {
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.cull_pipeline);
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.cull_layout,
                0,
                &[self.cull_set_pass2],
                &[],
            );
            let max_rej = total_instances.min(self.max_instances as u32);
            for (b, &(base, count)) in buckets.iter().enumerate() {
                if count == 0 || max_rej == 0 {
                    continue;
                }
                let pc = CullBucketPc {
                    base_instance: base,
                    instance_count: max_rej,
                    cmd_offset: base,
                    bucket_and_pass: (b as u32) | (1u32 << 16),
                };
                d.cmd_push_constants(
                    cmd,
                    self.cull_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    as_pod_bytes(std::slice::from_ref(&pc)),
                );
                d.cmd_dispatch(cmd, max_rej.div_ceil(64), 1, 1);
            }
        }
        self.barrier_indirect_ready(d, cmd, self.indirect_pass2.buffer);
    }

    fn barrier_indirect_ready(&self, d: &ash::Device, cmd: vk::CommandBuffer, ind: vk::Buffer) {
        cmd_buffer_barrier2(
            d,
            cmd,
            ind,
            0,
            vk::WHOLE_SIZE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::DRAW_INDIRECT,
            vk::AccessFlags2::INDIRECT_COMMAND_READ,
        );
        cmd_buffer_barrier2(
            d,
            cmd,
            self.counter_buf.buffer,
            0,
            vk::WHOLE_SIZE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::DRAW_INDIRECT | vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::INDIRECT_COMMAND_READ | vk::AccessFlags2::TRANSFER_READ,
        );
    }

    #[allow(unsafe_code)]
    pub(crate) fn record_build_hiz_chain(
        &mut self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        int_w: u32,
        int_h: u32,
    ) {
        let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
        let (mut sw, mut sh) = (int_w, int_h);
        let (mut dw, mut dh) = (self.hiz_w, self.hiz_h);
        unsafe { d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.minz_pipeline) };
        for m in 0..self.mip_levels {
            cmd_image_barrier2_ex(
                d,
                cmd,
                self.hiz_pyramid.image,
                vk::ImageAspectFlags::COLOR,
                m,
                1,
                0,
                1,
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                comp,
                vk::AccessFlags2::NONE,
                comp,
                vk::AccessFlags2::SHADER_WRITE,
            );
            let pc = MinZPushConstants {
                src_width: sw,
                src_height: sh,
                dst_width: dw,
                dst_height: dh,
            };
            unsafe {
                d.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    self.minz_layout,
                    0,
                    &[self.minz_sets[m as usize]],
                    &[],
                );
                d.cmd_push_constants(
                    cmd,
                    self.minz_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    as_pod_bytes(std::slice::from_ref(&pc)),
                );
                d.cmd_dispatch(cmd, dw.div_ceil(8), dh.div_ceil(8), 1);
            }
            cmd_image_barrier2_ex(
                d,
                cmd,
                self.hiz_pyramid.image,
                vk::ImageAspectFlags::COLOR,
                m,
                1,
                0,
                1,
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                comp,
                vk::AccessFlags2::SHADER_WRITE,
                comp,
                vk::AccessFlags2::SHADER_READ,
            );
            sw = dw;
            sh = dh;
            dw = (dw / 2).max(1);
            dh = (dh / 2).max(1);
        }
        self.hiz_initialized = true;
    }

    #[allow(unsafe_code)]
    pub(crate) fn record_copy_counters_readback(&self, d: &ash::Device, cmd: vk::CommandBuffer) {
        unsafe {
            d.cmd_copy_buffer(
                cmd,
                self.counter_buf.buffer,
                self.counter_readback.buffer,
                &[vk::BufferCopy {
                    src_offset: 0,
                    dst_offset: 0,
                    size: 64,
                }],
            );
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn read_counter_snapshot(&self, d: &ash::Device) -> HiZCounterSnapshot {
        let mut words = [0u32; 16];
        if let Ok(ptr) = unsafe {
            d.map_memory(
                self.counter_readback.memory,
                0,
                64,
                vk::MemoryMapFlags::empty(),
            )
        } {
            unsafe {
                std::ptr::copy_nonoverlapping(ptr as *const u32, words.as_mut_ptr(), 16);
                d.unmap_memory(self.counter_readback.memory);
            }
        }
        HiZCounterSnapshot {
            visible_count: words[15] + words[14],
            culled_count: words[6].saturating_sub(words[14]),
            pass2_recovered: words[14],
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, d: &ash::Device) {
        for b in [
            &mut self.rejected_buf,
            &mut self.counter_readback,
            &mut self.counter_buf,
            &mut self.indirect_pass2,
            &mut self.indirect_pass1,
            &mut self.cull_ubo,
        ] {
            b.destroy(d);
        }
        for v in self.mip_views.drain(..) {
            unsafe { d.destroy_image_view(v, None) };
        }
        self.hiz_pyramid.destroy(d);
        unsafe {
            d.destroy_sampler(self.hiz_sampler, None);
            d.destroy_pipeline(self.cull_pipeline, None);
            d.destroy_pipeline_layout(self.cull_layout, None);
            d.destroy_descriptor_pool(self.cull_pool, None);
            d.destroy_descriptor_set_layout(self.cull_set_layout, None);
            d.destroy_pipeline(self.minz_pipeline, None);
            d.destroy_pipeline_layout(self.minz_layout, None);
            d.destroy_descriptor_pool(self.minz_pool, None);
            d.destroy_descriptor_set_layout(self.minz_set_layout, None);
        }
    }
}
