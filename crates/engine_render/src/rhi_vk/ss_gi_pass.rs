//! Reusable Vulkan 1.3 compute stage helper for Phase 7-C lighting passes.

use crate::rhi::RenderError;
use crate::rhi_vk::pipeline::create_shader_module;
use ash::vk;
use std::ffi::CString;

/// Self-contained compute pipeline + descriptor set layout + allocated set.
pub struct ComputeStage {
    pub set_layout: vk::DescriptorSetLayout,
    pub desc_set: vk::DescriptorSet,
    pub pipe_layout: vk::PipelineLayout,
    pub pipeline: vk::Pipeline,
}

impl ComputeStage {
    #[allow(unsafe_code)]
    pub fn create(
        dev: &ash::Device,
        pool: vk::DescriptorPool,
        bindings: &[(u32, vk::DescriptorType)],
        push_constant_bytes: u32,
        spv: &[u32],
        entry: &str,
    ) -> Result<Self, RenderError> {
        let vk_bindings: Vec<_> = bindings
            .iter()
            .map(|&(b, ty)| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(b)
                    .descriptor_type(ty)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE)
            })
            .collect();
        let set_layout = unsafe {
            dev.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&vk_bindings),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let desc_set = unsafe {
            dev.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&[set_layout]),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];

        let pc_range = if push_constant_bytes > 0 {
            vec![
                vk::PushConstantRange::default()
                    .stage_flags(vk::ShaderStageFlags::COMPUTE)
                    .offset(0)
                    .size(push_constant_bytes),
            ]
        } else {
            Vec::new()
        };
        let pipe_layout = unsafe {
            dev.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[set_layout])
                    .push_constant_ranges(&pc_range),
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
                    .layout(pipe_layout)],
                None,
            )
        };
        unsafe { dev.destroy_shader_module(module, None) };
        let pipeline = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];
        Ok(Self {
            set_layout,
            desc_set,
            pipe_layout,
            pipeline,
        })
    }

    #[allow(unsafe_code)]
    pub fn dispatch(&self, dev: &ash::Device, cmd: vk::CommandBuffer, pc: &[u8], w: u32, h: u32) {
        unsafe {
            dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, self.pipeline);
            dev.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.pipe_layout,
                0,
                &[self.desc_set],
                &[],
            );
            if !pc.is_empty() {
                dev.cmd_push_constants(cmd, self.pipe_layout, vk::ShaderStageFlags::COMPUTE, 0, pc);
            }
            dev.cmd_dispatch(cmd, w.div_ceil(8), h.div_ceil(8), 1);
        }
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, dev: &ash::Device) {
        unsafe {
            if self.pipeline != vk::Pipeline::null() {
                dev.destroy_pipeline(self.pipeline, None);
                self.pipeline = vk::Pipeline::null();
            }
            if self.pipe_layout != vk::PipelineLayout::null() {
                dev.destroy_pipeline_layout(self.pipe_layout, None);
                self.pipe_layout = vk::PipelineLayout::null();
            }
            if self.set_layout != vk::DescriptorSetLayout::null() {
                dev.destroy_descriptor_set_layout(self.set_layout, None);
                self.set_layout = vk::DescriptorSetLayout::null();
            }
        }
    }
}

/// Writes a uniform buffer descriptor to `(set, binding)`.
#[allow(unsafe_code)]
pub fn write_ubo(dev: &ash::Device, set: vk::DescriptorSet, binding: u32, buf: vk::Buffer) {
    let info = [vk::DescriptorBufferInfo::default()
        .buffer(buf)
        .offset(0)
        .range(vk::WHOLE_SIZE)];
    let w = [vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(binding)
        .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
        .buffer_info(&info)];
    unsafe { dev.update_descriptor_sets(&w, &[]) };
}

/// Writes a storage buffer descriptor to `(set, binding)`.
#[allow(unsafe_code)]
pub fn write_ssbo(dev: &ash::Device, set: vk::DescriptorSet, binding: u32, buf: vk::Buffer) {
    let info = [vk::DescriptorBufferInfo::default()
        .buffer(buf)
        .offset(0)
        .range(vk::WHOLE_SIZE)];
    let w = [vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(binding)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .buffer_info(&info)];
    unsafe { dev.update_descriptor_sets(&w, &[]) };
}

/// Writes a combined image sampler descriptor to `(set, binding)` in `SHADER_READ_ONLY_OPTIMAL`.
#[allow(unsafe_code)]
pub fn write_sampled(
    dev: &ash::Device,
    set: vk::DescriptorSet,
    binding: u32,
    sampler: vk::Sampler,
    view: vk::ImageView,
) {
    write_sampled_with_layout(
        dev,
        set,
        binding,
        sampler,
        view,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
    );
}

/// Writes a combined image sampler descriptor with an explicit `VkImageLayout`.
#[allow(unsafe_code)]
pub fn write_sampled_with_layout(
    dev: &ash::Device,
    set: vk::DescriptorSet,
    binding: u32,
    sampler: vk::Sampler,
    view: vk::ImageView,
    layout: vk::ImageLayout,
) {
    let info = [vk::DescriptorImageInfo::default()
        .sampler(sampler)
        .image_view(view)
        .image_layout(layout)];
    let w = [vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(binding)
        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
        .image_info(&info)];
    unsafe { dev.update_descriptor_sets(&w, &[]) };
}

/// Writes a storage image descriptor (`GENERAL` layout) to `(set, binding)`.
#[allow(unsafe_code)]
pub fn write_storage_img(
    dev: &ash::Device,
    set: vk::DescriptorSet,
    binding: u32,
    view: vk::ImageView,
) {
    let info = [vk::DescriptorImageInfo::default()
        .image_view(view)
        .image_layout(vk::ImageLayout::GENERAL)];
    let w = [vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(binding)
        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
        .image_info(&info)];
    unsafe { dev.update_descriptor_sets(&w, &[]) };
}
