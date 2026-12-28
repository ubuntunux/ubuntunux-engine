//! Live RenderGraph AOV Inspector Vulkan compute pipeline (`Phase 7-A`, `ADR-008`).
//!
//! Supports inspecting `2D`, `2DArray`, `3D` (Froxel), and `Cube` (IBL) targets
//! at display resolution (`1.0x`) with zero VVL warnings by binding fallback views
//! to unused descriptor slots.

use crate::passes::{AovInspectConfig, AovPushConstants, AovTargetInfo, AovViewType};
use crate::rhi::RenderError;
use crate::rhi_vk::aov_images::{OwnedAovImage, build_demo_aov_images};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::resources::GpuImage;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use std::collections::BTreeMap;
use std::ffi::CString;

pub(crate) struct AovInspectorPipeline {
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    pipeline_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    sampler: vk::Sampler,
    output_storage: GpuImage,
    fb_2d: OwnedAovImage,
    fb_2d_array: OwnedAovImage,
    fb_3d: OwnedAovImage,
    fb_cube: OwnedAovImage,
    pub(crate) registered_targets: BTreeMap<String, OwnedAovImage>,
}

impl AovInspectorPipeline {
    #[allow(unsafe_code)]
    pub(crate) fn create(
        ctx: &VkContext,
        display_width: u32,
        display_height: u32,
        comp_spirv: &[u32],
        entry: &str,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let sampler_binding = |b: u32| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(b)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
        };
        let bindings = [
            sampler_binding(0),
            sampler_binding(1),
            sampler_binding(2),
            sampler_binding(3),
            vk::DescriptorSetLayoutBinding::default()
                .binding(4)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        ];
        let set_layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        let set_layout = unsafe { dev.create_descriptor_set_layout(&set_layout_info, None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let pool_sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                descriptor_count: 4,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_IMAGE,
                descriptor_count: 1,
            },
        ];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&pool_sizes);
        let pool = unsafe { dev.create_descriptor_pool(&pool_info, None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let set_layouts = [set_layout];
        let push_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .offset(0)
            .size(std::mem::size_of::<AovPushConstants>() as u32)];
        let layout_info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(&set_layouts)
            .push_constant_ranges(&push_range);
        let pipeline_layout = unsafe { dev.create_pipeline_layout(&layout_info, None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let module = create_shader_module(dev, comp_spirv)?;
        let entry_c = CString::new(entry).map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(&entry_c);
        let cp_info = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(pipeline_layout);
        let res =
            unsafe { dev.create_compute_pipelines(vk::PipelineCache::null(), &[cp_info], None) };
        unsafe { dev.destroy_shader_module(module, None) };
        let pipeline = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];

        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .max_lod(vk::LOD_CLAMP_NONE);
        let sampler = unsafe { dev.create_sampler(&sampler_info, None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let alloc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(pool)
            .set_layouts(&set_layouts);
        let set = unsafe { dev.allocate_descriptor_sets(&alloc) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];

        let output_storage = GpuImage::create_2d(
            ctx,
            display_width.max(1),
            display_height.max(1),
            1,
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
            vk::ImageAspectFlags::COLOR,
        )?;

        let fb_2d = OwnedAovImage::create_and_upload(
            ctx,
            "__fb_2d",
            AovViewType::Texture2D,
            1,
            1,
            1,
            &[24, 24, 28, 255],
        )?;
        let fb_2d_array = OwnedAovImage::create_and_upload(
            ctx,
            "__fb_2d_array",
            AovViewType::Texture2DArray,
            1,
            1,
            2,
            &[24, 24, 28, 255, 48, 48, 56, 255],
        )?;
        let fb_3d = OwnedAovImage::create_and_upload(
            ctx,
            "__fb_3d",
            AovViewType::Texture3D,
            2,
            2,
            2,
            &[40; 2 * 2 * 2 * 4],
        )?;
        let fb_cube = OwnedAovImage::create_and_upload(
            ctx,
            "__fb_cube",
            AovViewType::TextureCube,
            1,
            1,
            6,
            &[32, 48, 64, 255].repeat(6),
        )?;

        Ok(Self {
            set_layout,
            pool,
            set,
            pipeline_layout,
            pipeline,
            sampler,
            output_storage,
            fb_2d,
            fb_2d_array,
            fb_3d,
            fb_cube,
            registered_targets: BTreeMap::new(),
        })
    }

    pub(crate) fn resize_output(
        &mut self,
        ctx: &VkContext,
        display_width: u32,
        display_height: u32,
    ) -> Result<(), RenderError> {
        let (w, h) = (display_width.max(1), display_height.max(1));
        if self.output_storage.width == w && self.output_storage.height == h {
            return Ok(());
        }
        ctx.wait_idle();
        self.output_storage.destroy(&ctx.device);
        self.output_storage = GpuImage::create_2d(
            ctx,
            w,
            h,
            1,
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
            vk::ImageAspectFlags::COLOR,
        )?;
        Ok(())
    }

    pub(crate) fn register_demo_targets(&mut self, ctx: &VkContext) -> Result<(), RenderError> {
        let items = build_demo_aov_images(ctx)?;
        ctx.wait_idle();
        for (k, v) in items {
            if let Some(mut old) = self.registered_targets.insert(k, v) {
                old.destroy(&ctx.device);
            }
        }
        Ok(())
    }

    pub(crate) fn list_targets(&self, internal_w: u32, internal_h: u32) -> Vec<AovTargetInfo> {
        let mut out = vec![AovTargetInfo {
            name: "internal_color".to_owned(),
            view_type: AovViewType::Texture2D,
            width: internal_w,
            height: internal_h,
            depth_or_layers: 1,
            mip_levels: 1,
        }];
        for img in self.registered_targets.values() {
            out.push(img.info.clone());
        }
        out
    }

    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn record_dispatch(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        cfg: &AovInspectConfig,
        internal_color_view: vk::ImageView,
        display_image: vk::Image,
        display_width: u32,
        display_height: u32,
    ) {
        let (view_type, view_2d, view_arr, view_3d, view_cube) =
            if cfg.target_name == "internal_color" {
                (
                    AovViewType::Texture2D,
                    internal_color_view,
                    self.fb_2d_array.view,
                    self.fb_3d.view,
                    self.fb_cube.view,
                )
            } else if let Some(target) = self.registered_targets.get(&cfg.target_name) {
                match target.info.view_type {
                    AovViewType::Texture2D => (
                        AovViewType::Texture2D,
                        target.view,
                        self.fb_2d_array.view,
                        self.fb_3d.view,
                        self.fb_cube.view,
                    ),
                    AovViewType::Texture2DArray => (
                        AovViewType::Texture2DArray,
                        self.fb_2d.view,
                        target.view,
                        self.fb_3d.view,
                        self.fb_cube.view,
                    ),
                    AovViewType::Texture3D => (
                        AovViewType::Texture3D,
                        self.fb_2d.view,
                        self.fb_2d_array.view,
                        target.view,
                        self.fb_cube.view,
                    ),
                    AovViewType::TextureCube => (
                        AovViewType::TextureCube,
                        self.fb_2d.view,
                        self.fb_2d_array.view,
                        self.fb_3d.view,
                        target.view,
                    ),
                }
            } else {
                (
                    AovViewType::Texture2D,
                    internal_color_view,
                    self.fb_2d_array.view,
                    self.fb_3d.view,
                    self.fb_cube.view,
                )
            };

        let mk_sampled = |v: vk::ImageView| {
            [vk::DescriptorImageInfo::default()
                .sampler(self.sampler)
                .image_view(v)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
        };
        let (i2d, iarr, i3d, icube) = (
            mk_sampled(view_2d),
            mk_sampled(view_arr),
            mk_sampled(view_3d),
            mk_sampled(view_cube),
        );
        let iout = [vk::DescriptorImageInfo::default()
            .image_view(self.output_storage.view)
            .image_layout(vk::ImageLayout::GENERAL)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&i2d),
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&iarr),
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(2)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&i3d),
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(3)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&icube),
            vk::WriteDescriptorSet::default()
                .dst_set(self.set)
                .dst_binding(4)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&iout),
        ];
        unsafe { device.update_descriptor_sets(&writes, &[]) };

        cmd_image_barrier2_ex(
            device,
            cmd,
            self.output_storage.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            vk::PipelineStageFlags2::TOP_OF_PIPE,
            vk::AccessFlags2::NONE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
        );

        let pc = AovPushConstants::from_config(cfg, view_type, display_width, display_height);
        unsafe {
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.pipeline);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[self.set],
                &[],
            );
            let pc_bytes = std::slice::from_raw_parts(
                (&pc as *const AovPushConstants) as *const u8,
                std::mem::size_of::<AovPushConstants>(),
            );
            device.cmd_push_constants(
                cmd,
                self.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                pc_bytes,
            );
            device.cmd_dispatch(cmd, pc.rect_w.div_ceil(8), pc.rect_h.div_ceil(8), 1);
        }

        cmd_image_barrier2_ex(
            device,
            cmd,
            self.output_storage.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_READ,
        );

        let rect_end = vk::Offset3D {
            x: (pc.rect_x + pc.rect_w) as i32,
            y: (pc.rect_y + pc.rect_h) as i32,
            z: 1,
        };
        let rect_start = vk::Offset3D {
            x: pc.rect_x as i32,
            y: pc.rect_y as i32,
            z: 0,
        };
        let sub = vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        };
        let region = [vk::ImageBlit {
            src_subresource: sub,
            src_offsets: [rect_start, rect_end],
            dst_subresource: sub,
            dst_offsets: [rect_start, rect_end],
        }];
        unsafe {
            device.cmd_blit_image(
                cmd,
                self.output_storage.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                display_image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &region,
                vk::Filter::NEAREST,
            );
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, device: &ash::Device) {
        for mut img in std::mem::take(&mut self.registered_targets).into_values() {
            img.destroy(device);
        }
        self.fb_2d.destroy(device);
        self.fb_2d_array.destroy(device);
        self.fb_3d.destroy(device);
        self.fb_cube.destroy(device);
        self.output_storage.destroy(device);
        unsafe {
            if self.sampler != vk::Sampler::null() {
                device.destroy_sampler(self.sampler, None);
                self.sampler = vk::Sampler::null();
            }
            if self.pipeline != vk::Pipeline::null() {
                device.destroy_pipeline(self.pipeline, None);
                self.pipeline = vk::Pipeline::null();
            }
            if self.pipeline_layout != vk::PipelineLayout::null() {
                device.destroy_pipeline_layout(self.pipeline_layout, None);
                self.pipeline_layout = vk::PipelineLayout::null();
            }
            if self.pool != vk::DescriptorPool::null() {
                device.destroy_descriptor_pool(self.pool, None);
                self.pool = vk::DescriptorPool::null();
            }
            if self.set_layout != vk::DescriptorSetLayout::null() {
                device.destroy_descriptor_set_layout(self.set_layout, None);
                self.set_layout = vk::DescriptorSetLayout::null();
            }
        }
    }
}
