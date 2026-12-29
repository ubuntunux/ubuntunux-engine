//! Forward water / refractive solid graphics pipeline builder for `OceanIfftPass`.

use crate::rhi::{RenderError, ShaderBinaryPair, StaticVertex};
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use std::ffi::CString;
use std::mem::offset_of;

pub(crate) fn img_barrier(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    img: vk::Image,
    old_l: vk::ImageLayout,
    new_l: vk::ImageLayout,
    dst_stage: vk::PipelineStageFlags2,
    dst_acc: vk::AccessFlags2,
) {
    cmd_image_barrier2_ex(
        d,
        cmd,
        img,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        old_l,
        new_l,
        vk::PipelineStageFlags2::ALL_COMMANDS,
        vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
        dst_stage,
        dst_acc,
    );
}

#[allow(unsafe_code)]
pub(crate) fn build_water_pipe(
    dev: &ash::Device,
    bindless_layout: vk::DescriptorSetLayout,
    water_set_layout: vk::DescriptorSetLayout,
    sh: &ShaderBinaryPair,
) -> Result<(vk::PipelineLayout, vk::Pipeline), RenderError> {
    let layout = unsafe {
        dev.create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&[bindless_layout, water_set_layout]),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let vs_mod = create_shader_module(dev, &sh.vertex_spirv)?;
    let fs_mod = create_shader_module(dev, &sh.fragment_spirv)?;
    let vs_e =
        CString::new(sh.vertex_entry.as_str()).map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let fs_e =
        CString::new(sh.fragment_entry.as_str()).map_err(|e| RenderError::Vulkan(e.to_string()))?;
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
    let blends = [vk::PipelineColorBlendAttachmentState::default()
        .blend_enable(true)
        .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
        .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .color_blend_op(vk::BlendOp::ADD)
        .src_alpha_blend_factor(vk::BlendFactor::ONE)
        .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .alpha_blend_op(vk::BlendOp::ADD)
        .color_write_mask(vk::ColorComponentFlags::RGBA)];
    let cb = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends);
    let dyn_states = vk::PipelineDynamicStateCreateInfo::default()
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
        .dynamic_state(&dyn_states)
        .layout(layout)
        .push_next(&mut rendering)];
    let res = unsafe { dev.create_graphics_pipelines(vk::PipelineCache::null(), &gp, None) };
    unsafe {
        dev.destroy_shader_module(vs_mod, None);
        dev.destroy_shader_module(fs_mod, None);
    }
    let pipe = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];
    Ok((layout, pipe))
}
