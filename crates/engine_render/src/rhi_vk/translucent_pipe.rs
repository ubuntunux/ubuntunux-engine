//! Forward translucent graphics pipeline helper for `water_surface.slang` & `forward_stylized_fx.slang` (`Phase 7-D`).

use crate::rhi::{RenderError, ShaderBinaryPair, StaticVertex};
use crate::rhi_vk::bindless::GBufferPushConstants;
use crate::rhi_vk::pipeline::create_shader_module;
use ash::vk;
use std::ffi::CString;
use std::mem::offset_of;

pub(crate) struct ForwardTranslucentPipe {
    pub pipe_layout: vk::PipelineLayout,
    pub pipeline: vk::Pipeline,
}

impl ForwardTranslucentPipe {
    #[allow(unsafe_code)]
    pub(crate) fn create(
        dev: &ash::Device,
        set_layouts: &[vk::DescriptorSetLayout],
        shaders: &ShaderBinaryPair,
        additive: bool,
    ) -> Result<Self, RenderError> {
        let pc_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(std::mem::size_of::<GBufferPushConstants>() as u32)];
        let pipe_layout = unsafe {
            dev.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(set_layouts)
                    .push_constant_ranges(&pc_range),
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
            .stride(StaticVertex::BYTE_SIZE as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attrs = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(offset_of!(StaticVertex, position) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(offset_of!(StaticVertex, normal) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(2)
                .binding(0)
                .format(vk::Format::R32G32_SFLOAT)
                .offset(offset_of!(StaticVertex, uv) as u32),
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
        let dst_blend = if additive {
            vk::BlendFactor::ONE
        } else {
            vk::BlendFactor::ONE_MINUS_SRC_ALPHA
        };
        let blends = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(dst_blend)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)];
        let cb = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends);
        let dyn_s = vk::PipelineDynamicStateCreateInfo::default()
            .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let color_fmts = [vk::Format::R16G16B16A16_SFLOAT];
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
            if self.pipeline != vk::Pipeline::null() {
                dev.destroy_pipeline(self.pipeline, None);
                self.pipeline = vk::Pipeline::null();
            }
            if self.pipe_layout != vk::PipelineLayout::null() {
                dev.destroy_pipeline_layout(self.pipe_layout, None);
                self.pipe_layout = vk::PipelineLayout::null();
            }
        }
    }
}
