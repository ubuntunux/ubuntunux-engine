//! Real Vulkan 1.3 Compute Look-Dev Post-FX pass (`lookdev_postfx.comp`, `Phase 3`, `ADR-002`).
//!
//! Uses `R8G8B8A8_UNORM` storage images (never `R8G8B8A8_SRGB` as `STORAGE_IMAGE`) and
//! records 3 distinct hardware-timed profiler passes:
//! 1. `scene_depth_and_pbr_pass`
//! 2. `lookdev_postfx_compute`
//! 3. `readback_transfer`

use crate::rhi::RenderError;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::renderer::VkRenderer;
use crate::rhi_vk::resources::GpuImage;
use ash::vk;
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
    pub(crate) descriptor_set: vk::DescriptorSet,
    pub(crate) pipeline_layout: vk::PipelineLayout,
    pub(crate) pipeline: vk::Pipeline,
    #[allow(dead_code)]
    src_storage: GpuImage,
    #[allow(dead_code)]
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
    pub(crate) fn update_storage_views(
        &self,
        device: &ash::Device,
        src_view: vk::ImageView,
        dst_view: vk::ImageView,
    ) {
        let src_info = [vk::DescriptorImageInfo::default()
            .image_view(src_view)
            .image_layout(vk::ImageLayout::GENERAL)];
        let dst_info = [vk::DescriptorImageInfo::default()
            .image_view(dst_view)
            .image_layout(vk::ImageLayout::GENERAL)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.descriptor_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&src_info),
            vk::WriteDescriptorSet::default()
                .dst_set(self.descriptor_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(&dst_info),
        ];
        // SAFETY: Valid descriptor set and live GENERAL-layout storage views.
        unsafe { device.update_descriptor_sets(&writes, &[]) };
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
}
