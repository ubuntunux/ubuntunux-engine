//! Reversed-Z `Hi-Z` pyramid + GPU-Driven Indirect Culler (`Phase 7-B`).

use crate::rhi::RenderError;
use crate::rhi_vk::arena::{CullPushConstants, MinZPushConstants, create_compute_pipe};
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::transfer::{cmd_buffer_barrier2, cmd_image_barrier2_ex};
use ash::vk;

/// GPU-Driven Frustum + Reversed-Z Hi-Z culling and Indirect Draw compaction engine.
pub struct HiZIndirectCuller {
    minz_set_layout: vk::DescriptorSetLayout,
    minz_pool: vk::DescriptorPool,
    minz_set: vk::DescriptorSet,
    minz_layout: vk::PipelineLayout,
    minz_pipeline: vk::Pipeline,
    cull_set_layout: vk::DescriptorSetLayout,
    cull_pool: vk::DescriptorPool,
    cull_set: vk::DescriptorSet,
    cull_layout: vk::PipelineLayout,
    cull_pipeline: vk::Pipeline,
    hiz_sampler: vk::Sampler,
    pub hiz_pyramid: GpuImage,
    pub indirect_buffer: GpuBuffer,
    pub count_buffer: GpuBuffer,
    pub count_readback: GpuBuffer,
    pub max_instances: usize,
    pub draw_indirect_count_supported: bool,
}

impl HiZIndirectCuller {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub fn create(
        ctx: &VkContext,
        width: u32,
        height: u32,
        max_instances: usize,
        minz_spv: &[u32],
        minz_entry: &str,
        cull_spv: &[u32],
        cull_entry: &str,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let max_instances = max_instances.max(1);
        let hw = (width / 2).max(1);
        let hh = (height / 2).max(1);
        let hiz_pyramid = GpuImage::create_2d(
            ctx,
            hw,
            hh,
            1,
            vk::Format::R32_SFLOAT,
            vk::ImageUsageFlags::STORAGE
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;
        let hiz_sampler = unsafe {
            dev.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::NEAREST)
                    .min_filter(vk::Filter::NEAREST)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        // Min-Z pipeline
        let minz_bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        ];
        let minz_set_layout = unsafe {
            dev.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&minz_bindings),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let minz_pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 1,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_IMAGE,
                            descriptor_count: 1,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let minz_set = unsafe {
            dev.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(minz_pool)
                    .set_layouts(&[minz_set_layout]),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];
        let (minz_layout, minz_pipeline) = create_compute_pipe(
            dev,
            minz_set_layout,
            std::mem::size_of::<MinZPushConstants>() as u32,
            minz_spv,
            minz_entry,
        )?;

        // Cull pipeline
        let cull_bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(3)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        ];
        let cull_set_layout = unsafe {
            dev.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&cull_bindings),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let cull_pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_BUFFER,
                            descriptor_count: 3,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 1,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let cull_set = unsafe {
            dev.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(cull_pool)
                    .set_layouts(&[cull_set_layout]),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];
        let (cull_layout, cull_pipeline) = create_compute_pipe(
            dev,
            cull_set_layout,
            std::mem::size_of::<CullPushConstants>() as u32,
            cull_spv,
            cull_entry,
        )?;

        let indirect_bytes =
            (max_instances * std::mem::size_of::<vk::DrawIndexedIndirectCommand>()) as u64;
        let indirect_buffer = GpuBuffer::create(
            ctx,
            indirect_bytes,
            vk::BufferUsageFlags::STORAGE_BUFFER
                | vk::BufferUsageFlags::INDIRECT_BUFFER
                | vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        let count_buffer = GpuBuffer::create(
            ctx,
            16,
            vk::BufferUsageFlags::STORAGE_BUFFER
                | vk::BufferUsageFlags::INDIRECT_BUFFER
                | vk::BufferUsageFlags::TRANSFER_DST
                | vk::BufferUsageFlags::TRANSFER_SRC,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        let count_readback = GpuBuffer::create(
            ctx,
            16,
            vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;

        // Initialize Hi-Z image layout to SHADER_READ_ONLY_OPTIMAL with cleared zeros.
        ctx.submit_one_shot(|d, cmd| {
            cmd_image_barrier2_ex(
                d,
                cmd,
                hiz_pyramid.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                0,
                1,
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_WRITE,
            );
            unsafe {
                d.cmd_clear_color_image(
                    cmd,
                    hiz_pyramid.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &vk::ClearColorValue { float32: [0.0; 4] },
                    &[vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    }],
                );
            }
            cmd_image_barrier2_ex(
                d,
                cmd,
                hiz_pyramid.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                0,
                1,
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_READ,
            );
        })?;

        Ok(Self {
            minz_set_layout,
            minz_pool,
            minz_set,
            minz_layout,
            minz_pipeline,
            cull_set_layout,
            cull_pool,
            cull_set,
            cull_layout,
            cull_pipeline,
            hiz_sampler,
            hiz_pyramid,
            indirect_buffer,
            count_buffer,
            count_readback,
            max_instances,
            draw_indirect_count_supported: ctx.draw_indirect_count_supported,
        })
    }

    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub fn record_cull_instances(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        instance_ssbo: vk::Buffer,
        instance_count: u32,
        frustum_planes: [[f32; 4]; 6],
        near_plane: f32,
        use_hiz: bool,
    ) {
        let inst_info = [vk::DescriptorBufferInfo::default()
            .buffer(instance_ssbo)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let hiz_info = [vk::DescriptorImageInfo::default()
            .sampler(self.hiz_sampler)
            .image_view(self.hiz_pyramid.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let ind_info = [vk::DescriptorBufferInfo::default()
            .buffer(self.indirect_buffer.buffer)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let cnt_info = [vk::DescriptorBufferInfo::default()
            .buffer(self.count_buffer.buffer)
            .offset(0)
            .range(16)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.cull_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&inst_info),
            vk::WriteDescriptorSet::default()
                .dst_set(self.cull_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&hiz_info),
            vk::WriteDescriptorSet::default()
                .dst_set(self.cull_set)
                .dst_binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&ind_info),
            vk::WriteDescriptorSet::default()
                .dst_set(self.cull_set)
                .dst_binding(3)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&cnt_info),
        ];
        unsafe {
            device.update_descriptor_sets(&writes, &[]);
            device.cmd_fill_buffer(cmd, self.count_buffer.buffer, 0, 4, 0);
        }
        cmd_buffer_barrier2(
            device,
            cmd,
            self.count_buffer.buffer,
            0,
            4,
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE,
        );
        let pc = CullPushConstants {
            instance_count,
            hiz_width: if use_hiz { self.hiz_pyramid.width } else { 0 },
            hiz_height: if use_hiz { self.hiz_pyramid.height } else { 0 },
            near_plane,
            frustum_planes,
        };
        unsafe {
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.cull_pipeline);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.cull_layout,
                0,
                &[self.cull_set],
                &[],
            );
            device.cmd_push_constants(
                cmd,
                self.cull_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                as_pod_bytes(std::slice::from_ref(&pc)),
            );
            device.cmd_dispatch(cmd, instance_count.div_ceil(64).max(1), 1, 1);
        }
        cmd_buffer_barrier2(
            device,
            cmd,
            self.indirect_buffer.buffer,
            0,
            vk::WHOLE_SIZE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::DRAW_INDIRECT,
            vk::AccessFlags2::INDIRECT_COMMAND_READ,
        );
        cmd_buffer_barrier2(
            device,
            cmd,
            self.count_buffer.buffer,
            0,
            4,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::DRAW_INDIRECT | vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::INDIRECT_COMMAND_READ | vk::AccessFlags2::TRANSFER_READ,
        );
        unsafe {
            device.cmd_copy_buffer(
                cmd,
                self.count_buffer.buffer,
                self.count_readback.buffer,
                &[vk::BufferCopy {
                    src_offset: 0,
                    dst_offset: 0,
                    size: 4,
                }],
            );
        }
    }

    #[allow(unsafe_code)]
    pub fn record_indirect_draw(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        max_draws: u32,
    ) {
        let stride = std::mem::size_of::<vk::DrawIndexedIndirectCommand>() as u32;
        unsafe {
            if self.draw_indirect_count_supported {
                device.cmd_draw_indexed_indirect_count(
                    cmd,
                    self.indirect_buffer.buffer,
                    0,
                    self.count_buffer.buffer,
                    0,
                    max_draws,
                    stride,
                );
            } else {
                device.cmd_draw_indexed_indirect(
                    cmd,
                    self.indirect_buffer.buffer,
                    0,
                    max_draws,
                    stride,
                );
            }
        }
    }

    #[allow(unsafe_code)]
    pub fn record_build_hiz(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        depth_view: vk::ImageView,
        src_w: u32,
        src_h: u32,
    ) {
        let src_info = [vk::DescriptorImageInfo::default()
            .sampler(self.hiz_sampler)
            .image_view(depth_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let dst_info = [vk::DescriptorImageInfo::default()
            .image_view(self.hiz_pyramid.view)
            .image_layout(vk::ImageLayout::GENERAL)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.minz_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&src_info),
            vk::WriteDescriptorSet::default()
                .dst_set(self.minz_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&dst_info),
        ];
        unsafe { device.update_descriptor_sets(&writes, &[]) };
        cmd_image_barrier2_ex(
            device,
            cmd,
            self.hiz_pyramid.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::ImageLayout::GENERAL,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
        );
        let pc = MinZPushConstants {
            src_width: src_w,
            src_height: src_h,
            dst_width: self.hiz_pyramid.width,
            dst_height: self.hiz_pyramid.height,
        };
        unsafe {
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.minz_pipeline);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.minz_layout,
                0,
                &[self.minz_set],
                &[],
            );
            device.cmd_push_constants(
                cmd,
                self.minz_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                as_pod_bytes(std::slice::from_ref(&pc)),
            );
            device.cmd_dispatch(
                cmd,
                self.hiz_pyramid.width.div_ceil(8),
                self.hiz_pyramid.height.div_ceil(8),
                1,
            );
        }
        cmd_image_barrier2_ex(
            device,
            cmd,
            self.hiz_pyramid.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
        );
    }

    pub fn read_visible_count(&self, device: &ash::Device) -> Result<u32, RenderError> {
        let mut buf = [0u8; 4];
        self.count_readback.read_bytes(device, &mut buf)?;
        Ok(u32::from_le_bytes(buf))
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, device: &ash::Device) {
        self.hiz_pyramid.destroy(device);
        self.indirect_buffer.destroy(device);
        self.count_buffer.destroy(device);
        self.count_readback.destroy(device);
        unsafe {
            for p in [self.minz_pipeline, self.cull_pipeline] {
                if p != vk::Pipeline::null() {
                    device.destroy_pipeline(p, None);
                }
            }
            for l in [self.minz_layout, self.cull_layout] {
                if l != vk::PipelineLayout::null() {
                    device.destroy_pipeline_layout(l, None);
                }
            }
            for pool in [self.minz_pool, self.cull_pool] {
                if pool != vk::DescriptorPool::null() {
                    device.destroy_descriptor_pool(pool, None);
                }
            }
            for sl in [self.minz_set_layout, self.cull_set_layout] {
                if sl != vk::DescriptorSetLayout::null() {
                    device.destroy_descriptor_set_layout(sl, None);
                }
            }
            if self.hiz_sampler != vk::Sampler::null() {
                device.destroy_sampler(self.hiz_sampler, None);
            }
        }
    }
}
