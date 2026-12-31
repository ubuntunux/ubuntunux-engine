//! Depth-only graphics pipeline builders and `DepthArrayImage` for `ShadowAtlasPass`.

use crate::assets_skinned::SkinnedVertex;
use crate::rhi::{RenderError, ShaderBinaryPair, StaticVertex};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::shadow_pass::ShadowDepthPc;
use ash::vk;
use std::ffi::CString;
use std::mem::offset_of;

pub(crate) struct DepthArrayImage {
    pub image: vk::Image,
    pub memory: vk::DeviceMemory,
    pub sampled_view: vk::ImageView,
    pub layer_views: Vec<vk::ImageView>,
}

impl DepthArrayImage {
    #[allow(unsafe_code)]
    pub(crate) fn create(
        ctx: &VkContext,
        w: u32,
        h: u32,
        layers: u32,
        view_type: vk::ImageViewType,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::D32_SFLOAT)
            .extent(vk::Extent3D {
                width: w,
                height: h,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(layers)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        let image = unsafe { dev.create_image(&info, None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let reqs = unsafe { dev.get_image_memory_requirements(image) };
        let mem_ty =
            ctx.find_memory_type(reqs.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        let memory = unsafe {
            dev.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(reqs.size)
                    .memory_type_index(mem_ty),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        unsafe { dev.bind_image_memory(image, memory, 0) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let sampled_view = unsafe {
            dev.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(view_type)
                    .format(vk::Format::D32_SFLOAT)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::DEPTH,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: layers,
                    }),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let mut layer_views = Vec::with_capacity(layers as usize);
        for l in 0..layers {
            let v = unsafe {
                dev.create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(vk::Format::D32_SFLOAT)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::DEPTH,
                            base_mip_level: 0,
                            level_count: 1,
                            base_array_layer: l,
                            layer_count: 1,
                        }),
                    None,
                )
            }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
            layer_views.push(v);
        }
        Ok(Self {
            image,
            memory,
            sampled_view,
            layer_views,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        unsafe {
            for v in self.layer_views.drain(..) {
                dev.destroy_image_view(v, None);
            }
            dev.destroy_image_view(self.sampled_view, None);
            dev.destroy_image(self.image, None);
            dev.free_memory(self.memory, None);
        }
    }
}

pub(crate) fn clear_depth_att(view: vk::ImageView) -> vk::RenderingAttachmentInfo<'static> {
    vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 1.0,
                stencil: 0,
            },
        })
}

#[allow(unsafe_code)]
pub(crate) fn build_depth_pipe(
    dev: &ash::Device,
    bindless_layout: vk::DescriptorSetLayout,
    sh: &ShaderBinaryPair,
    skinned: bool,
    cull_mode: vk::CullModeFlags,
) -> Result<(vk::PipelineLayout, vk::Pipeline), RenderError> {
    let push_range = [vk::PushConstantRange::default()
        .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
        .offset(0)
        .size(std::mem::size_of::<ShadowDepthPc>() as u32)];
    let layout = unsafe {
        dev.create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&[bindless_layout])
                .push_constant_ranges(&push_range),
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
    let binding_static = [vk::VertexInputBindingDescription::default()
        .binding(0)
        .stride(StaticVertex::BYTE_SIZE as u32)
        .input_rate(vk::VertexInputRate::VERTEX)];
    let binding_skin = [vk::VertexInputBindingDescription::default()
        .binding(0)
        .stride(std::mem::size_of::<SkinnedVertex>() as u32)
        .input_rate(vk::VertexInputRate::VERTEX)];
    let attrs_static = [
        vk::VertexInputAttributeDescription::default()
            .location(0)
            .binding(0)
            .format(vk::Format::R32G32B32_SFLOAT)
            .offset(offset_of!(StaticVertex, position) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(2)
            .binding(0)
            .format(vk::Format::R32G32_SFLOAT)
            .offset(offset_of!(StaticVertex, uv) as u32),
    ];
    let attrs_skin = [
        vk::VertexInputAttributeDescription::default()
            .location(0)
            .binding(0)
            .format(vk::Format::R32G32B32_SFLOAT)
            .offset(offset_of!(SkinnedVertex, position) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(4)
            .binding(0)
            .format(vk::Format::R16G16B16A16_UINT)
            .offset(offset_of!(SkinnedVertex, joints) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(5)
            .binding(0)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .offset(offset_of!(SkinnedVertex, weights) as u32),
    ];
    let vi = if skinned {
        vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&binding_skin)
            .vertex_attribute_descriptions(&attrs_skin)
    } else {
        vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&binding_static)
            .vertex_attribute_descriptions(&attrs_static)
    };
    let ia = vk::PipelineInputAssemblyStateCreateInfo::default()
        .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
    let vp = vk::PipelineViewportStateCreateInfo::default()
        .viewport_count(1)
        .scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default()
        .polygon_mode(vk::PolygonMode::FILL)
        .cull_mode(cull_mode)
        .front_face(vk::FrontFace::CLOCKWISE)
        .depth_bias_enable(true)
        .depth_bias_constant_factor(crate::rhi_vk::stoneage_ultra_constants::CSM_CONSTANT_BIAS)
        .depth_bias_slope_factor(crate::rhi_vk::stoneage_ultra_constants::CSM_SLOPE_BIAS)
        .line_width(1.0);
    let ms = vk::PipelineMultisampleStateCreateInfo::default()
        .rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let ds = vk::PipelineDepthStencilStateCreateInfo::default()
        .depth_test_enable(true)
        .depth_write_enable(true)
        .depth_compare_op(vk::CompareOp::LESS_OR_EQUAL);
    let cb = vk::PipelineColorBlendStateCreateInfo::default();
    let dyn_states = vk::PipelineDynamicStateCreateInfo::default()
        .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
    let mut rendering =
        vk::PipelineRenderingCreateInfo::default().depth_attachment_format(vk::Format::D32_SFLOAT);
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
