//! Compute & forward translucent Vulkan pipeline setup for `ParticlesFxPass` (`Phase 9-B`).

use crate::passes::{FxTranslucentPushConstants, FxVertex, ParticleSimPushConstants};
use crate::rhi::{RenderError, ShaderBinaryPair};
use crate::rhi_vk::pipeline::create_shader_module;
use ash::vk;
use std::ffi::CString;
use std::mem::offset_of;

pub struct Phase9bShaderBlobs<'a> {
    pub gbuffer_standard: &'a ShaderBinaryPair,
    pub particle_sim_cs: &'a [u32],
    pub fx_translucent: &'a ShaderBinaryPair,
}

pub(crate) struct ParticleComputePipe {
    pub(crate) set_layout: vk::DescriptorSetLayout,
    pub(crate) desc_pool: vk::DescriptorPool,
    pub(crate) desc_set: vk::DescriptorSet,
    pub(crate) pipe_layout: vk::PipelineLayout,
    pub(crate) pipeline: vk::Pipeline,
}

impl ParticleComputePipe {
    #[allow(unsafe_code)]
    pub(crate) fn create(dev: &ash::Device, cs_spirv: &[u32]) -> Result<Self, RenderError> {
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        ];
        let set_layout = unsafe {
            dev.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let pool_sizes = [vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(2)];
        let desc_pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&pool_sizes),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let desc_set = unsafe {
            dev.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(desc_pool)
                    .set_layouts(&[set_layout]),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];
        let pc_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .offset(0)
            .size(std::mem::size_of::<ParticleSimPushConstants>() as u32)];
        let pipe_layout = unsafe {
            dev.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[set_layout])
                    .push_constant_ranges(&pc_range),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let cs_mod = create_shader_module(dev, cs_spirv)?;
        let entry = CString::new("main").map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(cs_mod)
            .name(&entry);
        let cp = [vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(pipe_layout)];
        let res = unsafe { dev.create_compute_pipelines(vk::PipelineCache::null(), &cp, None) };
        unsafe { dev.destroy_shader_module(cs_mod, None) };
        let pipeline = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];
        Ok(Self {
            set_layout,
            desc_pool,
            desc_set,
            pipe_layout,
            pipeline,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn bind_buffers(&self, dev: &ash::Device, ssbo: vk::Buffer, vbo: vk::Buffer) {
        let info0 = [vk::DescriptorBufferInfo::default()
            .buffer(ssbo)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let info1 = [vk::DescriptorBufferInfo::default()
            .buffer(vbo)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(self.desc_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&info0),
            vk::WriteDescriptorSet::default()
                .dst_set(self.desc_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&info1),
        ];
        unsafe { dev.update_descriptor_sets(&writes, &[]) };
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        unsafe {
            dev.destroy_pipeline(self.pipeline, None);
            dev.destroy_pipeline_layout(self.pipe_layout, None);
            dev.destroy_descriptor_pool(self.desc_pool, None);
            dev.destroy_descriptor_set_layout(self.set_layout, None);
        }
    }
}

pub(crate) struct FxTranslucentPipe {
    pub(crate) pipe_layout: vk::PipelineLayout,
    pub(crate) pipeline: vk::Pipeline,
}

impl FxTranslucentPipe {
    #[allow(unsafe_code)]
    pub(crate) fn create(
        dev: &ash::Device,
        shaders: &ShaderBinaryPair,
    ) -> Result<Self, RenderError> {
        Self::create_with_format(dev, shaders, vk::Format::R8G8B8A8_UNORM)
    }

    #[allow(unsafe_code)]
    pub(crate) fn create_with_format(
        dev: &ash::Device,
        shaders: &ShaderBinaryPair,
        color_format: vk::Format,
    ) -> Result<Self, RenderError> {
        let pc_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX)
            .offset(0)
            .size(std::mem::size_of::<FxTranslucentPushConstants>() as u32)];
        let pipe_layout = unsafe {
            dev.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&pc_range),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let vs_mod = create_shader_module(dev, &shaders.vertex_spirv)?;
        let fs_mod = create_shader_module(dev, &shaders.fragment_spirv)?;
        let vs_e = CString::new(shaders.vertex_entry.as_str())
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let fs_e = CString::new(shaders.fragment_entry.as_str())
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vs_mod)
                .name(&vs_e),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fs_mod)
                .name(&fs_e),
        ];
        let binding = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<FxVertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attrs = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(offset_of!(FxVertex, pos_pad) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(offset_of!(FxVertex, uv_mode) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(2)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(offset_of!(FxVertex, color) as u32),
        ];
        let vi = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&binding)
            .vertex_attribute_descriptions(&attrs);
        let ia = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let vp = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::CLOCKWISE)
            .line_width(1.0);
        let ms = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let ds = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(false)
            .depth_compare_op(vk::CompareOp::GREATER_OR_EQUAL);
        let blends = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)];
        let cb = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends);
        let dyn_s = vk::PipelineDynamicStateCreateInfo::default()
            .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let color_fmts = [color_format];
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&color_fmts)
            .depth_attachment_format(vk::Format::D32_SFLOAT);
        let gp = [vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vi)
            .input_assembly_state(&ia)
            .viewport_state(&vp)
            .rasterization_state(&raster)
            .multisample_state(&ms)
            .depth_stencil_state(&ds)
            .color_blend_state(&cb)
            .dynamic_state(&dyn_s)
            .layout(pipe_layout)
            .push_next(&mut rendering)];
        let res = unsafe { dev.create_graphics_pipelines(vk::PipelineCache::null(), &gp, None) };
        unsafe {
            dev.destroy_shader_module(vs_mod, None);
            dev.destroy_shader_module(fs_mod, None);
        }
        let pipeline = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];
        Ok(Self {
            pipe_layout,
            pipeline,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        unsafe {
            dev.destroy_pipeline(self.pipeline, None);
            dev.destroy_pipeline_layout(self.pipe_layout, None);
        }
    }
}
