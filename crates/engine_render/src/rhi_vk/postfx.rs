//! Real Vulkan 1.3 Compute Look-Dev Post-FX pass (`lookdev_postfx.comp`, `Phase 3`, `ADR-002`).
//!
//! Uses `R8G8B8A8_UNORM` storage images (never `R8G8B8A8_SRGB` as `STORAGE_IMAGE`) and
//! records 3 distinct hardware-timed profiler passes:
//! 1. `scene_depth_and_pbr_pass`
//! 2. `lookdev_postfx_compute`
//! 3. `readback_transfer`

use crate::capture::{encode_rgba8_png, project_entity_bboxes};
use crate::passes::evaluate_atmosphere_probe;
use crate::rhi::{OffscreenFrameResult, RenderError};
use crate::rhi_vk::context::cmd_image_barrier2;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::renderer::VkRenderer;
use crate::rhi_vk::resources::GpuImage;
use ash::vk;
use core_schema::{OffscreenRenderTelemetry, RenderFramePacket};
use std::ffi::CString;

/// 48-byte push-constant block matching `shaders/glsl/postfx/lookdev_postfx.comp`.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct LookDevPushConstants {
    pub width: u32,
    pub height: u32,
    pub exposure: f32,
    pub auto_exposure_gain: f32,
    pub flags: u32,
    pub pixel_scale: u32,
    pub edge_outline_strength: f32,
    pub fog_strength: f32,
    pub dof_strength: f32,
    pub sky_tint_r: f32,
    pub sky_tint_g: f32,
    pub sky_tint_b: f32,
}

const _: () = assert!(std::mem::size_of::<LookDevPushConstants>() == 48);

pub(crate) struct LookDevPostFxPipeline {
    descriptor_set_layout: vk::DescriptorSetLayout,
    descriptor_pool: vk::DescriptorPool,
    descriptor_set: vk::DescriptorSet,
    pipeline_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    src_storage: GpuImage,
    dst_storage: GpuImage,
}

impl LookDevPostFxPipeline {
    #[allow(unsafe_code)]
    pub(crate) fn create(
        ctx: &crate::rhi_vk::context::VkContext,
        width: u32,
        height: u32,
        comp_spirv: &[u32],
        entry: &str,
    ) -> Result<Self, RenderError> {
        let device = &ctx.device;
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        ];
        let set_layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        let descriptor_set_layout =
            unsafe { device.create_descriptor_set_layout(&set_layout_info, None) }
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let pool_sizes = [vk::DescriptorPoolSize {
            ty: vk::DescriptorType::STORAGE_IMAGE,
            descriptor_count: 2,
        }];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&pool_sizes);
        let descriptor_pool = unsafe { device.create_descriptor_pool(&pool_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let set_layouts = [descriptor_set_layout];
        let push_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .offset(0)
            .size(std::mem::size_of::<LookDevPushConstants>() as u32)];
        let layout_info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(&set_layouts)
            .push_constant_ranges(&push_range);
        let pipeline_layout = unsafe { device.create_pipeline_layout(&layout_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let comp_module = create_shader_module(device, comp_spirv)?;
        let entry_c = CString::new(entry).map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(comp_module)
            .name(&entry_c);
        let cp_info = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(pipeline_layout);
        let pipeline_res =
            unsafe { device.create_compute_pipelines(vk::PipelineCache::null(), &[cp_info], None) };
        unsafe { device.destroy_shader_module(comp_module, None) };
        let pipeline = pipeline_res
            .map_err(|(_, err)| RenderError::Vulkan(format!("compute pipeline failed: {err}")))?[0];

        let src_storage = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::STORAGE,
            vk::ImageAspectFlags::COLOR,
        )?;
        let dst_storage = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
            vk::ImageAspectFlags::COLOR,
        )?;

        let alloc_info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(descriptor_pool)
            .set_layouts(&set_layouts);
        let descriptor_set = unsafe { device.allocate_descriptor_sets(&alloc_info) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?[0];

        let src_info = [vk::DescriptorImageInfo::default()
            .image_view(src_storage.view)
            .image_layout(vk::ImageLayout::GENERAL)];
        let dst_info = [vk::DescriptorImageInfo::default()
            .image_view(dst_storage.view)
            .image_layout(vk::ImageLayout::GENERAL)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(descriptor_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&src_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptor_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&dst_info),
        ];
        unsafe { device.update_descriptor_sets(&writes, &[]) };

        Ok(Self {
            descriptor_set_layout,
            descriptor_pool,
            descriptor_set,
            pipeline_layout,
            pipeline,
            src_storage,
            dst_storage,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, device: &ash::Device) {
        self.src_storage.destroy(device);
        self.dst_storage.destroy(device);
        unsafe {
            if self.pipeline != vk::Pipeline::null() {
                device.destroy_pipeline(self.pipeline, None);
                self.pipeline = vk::Pipeline::null();
            }
            if self.pipeline_layout != vk::PipelineLayout::null() {
                device.destroy_pipeline_layout(self.pipeline_layout, None);
                self.pipeline_layout = vk::PipelineLayout::null();
            }
            if self.descriptor_pool != vk::DescriptorPool::null() {
                device.destroy_descriptor_pool(self.descriptor_pool, None);
                self.descriptor_pool = vk::DescriptorPool::null();
            }
            if self.descriptor_set_layout != vk::DescriptorSetLayout::null() {
                device.destroy_descriptor_set_layout(self.descriptor_set_layout, None);
                self.descriptor_set_layout = vk::DescriptorSetLayout::null();
            }
        }
    }
}

impl VkRenderer {
    pub fn bindless_supported(&self) -> bool {
        self.ctx.bindless_supported
    }

    pub fn ray_query_supported(&self) -> bool {
        self.ctx.ray_query_supported
    }

    pub fn has_dedicated_transfer_queue(&self) -> bool {
        self.ctx.has_dedicated_transfer_queue
    }

    pub fn transfer_queue_family(&self) -> u32 {
        self.ctx.transfer_queue_family
    }

    /// Attaches the compiled `lookdev_postfx.comp` SPIR-V compute pipeline to this renderer.
    pub fn attach_lookdev_postfx(
        &mut self,
        comp_spirv: &[u32],
        entry: &str,
    ) -> Result<(), RenderError> {
        let new_pf = LookDevPostFxPipeline::create(
            &self.ctx,
            self.offscreen.width,
            self.offscreen.height,
            comp_spirv,
            entry,
        )?;
        self.ctx.wait_idle();
        if let Some(mut old) = self.postfx.replace(new_pf) {
            old.destroy(&self.ctx.device);
        }
        Ok(())
    }

    /// Renders a 3-pass offscreen frame: PBR Scene -> Look-Dev Compute Post-FX -> Readback Transfer.
    #[allow(unsafe_code)]
    pub fn render_offscreen_lookdev(
        &mut self,
        packet: &RenderFramePacket,
    ) -> Result<(Vec<u8>, OffscreenFrameResult), RenderError> {
        if self.postfx.is_none() {
            return self.render_offscreen_rgba(packet);
        }
        let width = self.offscreen.width;
        let height = self.offscreen.height;
        self.update_camera_ubo(packet, width, height)?;

        let probe = evaluate_atmosphere_probe(
            packet.environment.time_of_day_hours,
            packet.environment.sun_direction.y,
        );
        let auto_gain = if packet.lookdev.auto_exposure_enabled {
            let ev = (-probe.ambient_ev * 0.35).clamp(packet.lookdev.min_ev, packet.lookdev.max_ev);
            2.0_f32.powf(ev * 0.45)
        } else {
            1.0
        };
        let mut flags = 0u32;
        if packet.lookdev.pixel_art_16bit {
            flags |= 1;
        }
        if packet.lookdev.dof_aperture > 0.001 {
            flags |= 2;
        }
        if packet.lookdev.fog_scattering > 0.001 {
            flags |= 4;
        }
        let pc = LookDevPushConstants {
            width,
            height,
            exposure: packet.lookdev.exposure,
            auto_exposure_gain: auto_gain,
            flags,
            pixel_scale: packet.lookdev.pixel_scale.max(1),
            edge_outline_strength: packet.lookdev.edge_outline_strength,
            fog_strength: packet.lookdev.fog_scattering,
            dof_strength: packet.lookdev.dof_aperture,
            sky_tint_r: probe.horizon_rgb[0],
            sky_tint_g: probe.horizon_rgb[1],
            sky_tint_b: probe.horizon_rgb[2],
        };

        let alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.ctx.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let cmd = unsafe { self.ctx.device.allocate_command_buffers(&alloc) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?[0];
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        let (draw_count, triangle_count) = unsafe {
            let dev = &self.ctx.device;
            dev.begin_command_buffer(cmd, &begin)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            self.profiler.reset_for_frame(dev, cmd);

            // Pass 1: Scene PBR render pass
            let p1 = self
                .profiler
                .begin_pass(dev, cmd, "scene_depth_and_pbr_pass");
            cmd_image_barrier2(
                dev,
                cmd,
                self.offscreen.color.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            );
            cmd_image_barrier2(
                dev,
                cmd,
                self.offscreen.depth.image,
                vk::ImageAspectFlags::DEPTH,
                0,
                1,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                    | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
                vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
            );
            let counts = self.record_scene_pass(
                cmd,
                self.offscreen.color.view,
                self.offscreen.depth.view,
                width,
                height,
                packet,
            );
            self.profiler.end_pass(dev, cmd, p1);

            // Pass 2: Copy SRGB color -> UNORM storage image & dispatch Look-Dev Compute Post-FX
            let p2 = self.profiler.begin_pass(dev, cmd, "lookdev_postfx_compute");
            let pf = self.postfx.as_ref().expect("postfx checked above");
            cmd_image_barrier2(
                dev,
                cmd,
                self.offscreen.color.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_READ,
            );
            cmd_image_barrier2(
                dev,
                cmd,
                pf.src_storage.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_WRITE,
            );
            let copy_region = [vk::ImageCopy {
                src_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                src_offset: vk::Offset3D::default(),
                dst_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                dst_offset: vk::Offset3D::default(),
                extent: vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
            }];
            dev.cmd_copy_image(
                cmd,
                self.offscreen.color.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                pf.src_storage.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &copy_region,
            );
            cmd_image_barrier2(
                dev,
                cmd,
                pf.src_storage.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::GENERAL,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_READ,
            );
            cmd_image_barrier2(
                dev,
                cmd,
                pf.dst_storage.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_WRITE,
            );
            dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pf.pipeline);
            dev.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                pf.pipeline_layout,
                0,
                &[pf.descriptor_set],
                &[],
            );
            let pc_bytes = std::slice::from_raw_parts(
                (&pc as *const LookDevPushConstants) as *const u8,
                std::mem::size_of::<LookDevPushConstants>(),
            );
            dev.cmd_push_constants(
                cmd,
                pf.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                pc_bytes,
            );
            dev.cmd_dispatch(cmd, width.div_ceil(8), height.div_ceil(8), 1);
            self.profiler.end_pass(dev, cmd, p2);

            // Pass 3: Readback transfer to host-visible buffer
            let p3 = self.profiler.begin_pass(dev, cmd, "readback_transfer");
            cmd_image_barrier2(
                dev,
                cmd,
                pf.dst_storage.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_WRITE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_READ,
            );
            let b_copy = [vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D::default(),
                image_extent: vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
            }];
            dev.cmd_copy_image_to_buffer(
                cmd,
                pf.dst_storage.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                self.offscreen.readback.buffer,
                &b_copy,
            );
            self.profiler.end_pass(dev, cmd, p3);
            dev.end_command_buffer(cmd)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            counts
        };

        let fence = unsafe {
            self.ctx
                .device
                .create_fence(&vk::FenceCreateInfo::default(), None)
        }
        .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let cmds = [cmd];
        let submit = vk::SubmitInfo::default().command_buffers(&cmds);
        let submit_res = unsafe {
            self.ctx
                .device
                .queue_submit(self.ctx.graphics_queue, &[submit], fence)
                .and_then(|_| self.ctx.device.wait_for_fences(&[fence], true, u64::MAX))
        };
        unsafe {
            self.ctx.device.destroy_fence(fence, None);
            self.ctx
                .device
                .free_command_buffers(self.ctx.command_pool, &cmds);
        }
        submit_res.map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let (total_gpu_ms, passes) = self.profiler.resolve(&self.ctx.device);
        let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
        self.offscreen
            .readback
            .read_bytes(&self.ctx.device, &mut rgba)?;
        let png_bytes = encode_rgba8_png(&rgba, width, height)?;
        let entity_bboxes = project_entity_bboxes(packet, width, height);
        let (validation_error_count, validation_warning_count) = self.ctx.validation_counts();

        Ok((
            rgba,
            OffscreenFrameResult {
                png_bytes,
                telemetry: OffscreenRenderTelemetry {
                    width,
                    height,
                    device_name: self.ctx.device_name.clone(),
                    validation_enabled: self.ctx.validation_enabled,
                    validation_error_count,
                    validation_warning_count,
                    total_gpu_ms,
                    passes,
                    draw_count,
                    triangle_count,
                    entity_bboxes,
                },
            },
        ))
    }
}
