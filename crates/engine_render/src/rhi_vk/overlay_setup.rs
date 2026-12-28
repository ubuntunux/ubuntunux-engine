//! Native `1.0x` GPU Overlay Pipelines (`sprite_2d.slang` + `debug_wire.slang`) (`Phase 7-F`).

use crate::passes::DebugWireVertex;
use crate::rhi::{RenderError, ShaderBinaryPair};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::ss_gi_pass::write_sampled;
use crate::sprite2d::Sprite2dVertex;
use ash::vk;
use std::ffi::CString;
use std::mem::offset_of;

/// Compiled shader pairs needed for Phase 7-F native `1.0x` overlay rendering.
pub struct Phase7fShaderBlobs<'a> {
    pub gbuffer_standard: &'a ShaderBinaryPair,
    pub sprite_2d: &'a ShaderBinaryPair,
    pub debug_wire: &'a ShaderBinaryPair,
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Sprite2dPushConstants {
    pub ortho_view_proj: [[f32; 4]; 4],
    pub tint_rgba: [f32; 4],
    pub snap_params: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<Sprite2dPushConstants>() == 96);

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct DebugWirePushConstants {
    pub view_proj_cam_rel: [[f32; 4]; 4],
}
const _: () = assert!(std::mem::size_of::<DebugWirePushConstants>() == 64);

/// Maps top-left pixel coordinates `[0..w, 0..h]` to Vulkan NDC `[-1..1, -1..1]`.
pub fn screen_ortho_vk(w: f32, h: f32) -> [[f32; 4]; 4] {
    [
        [2.0 / w.max(1.0), 0.0, 0.0, 0.0],
        [0.0, 2.0 / h.max(1.0), 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [-1.0, -1.0, 0.0, 1.0],
    ]
}

/// Graphics pipeline + descriptor set for `sprite_2d.slang` (`UI` / `swash` / `Sprite2D`).
pub struct Sprite2dGpuPipe {
    pub set_layout: vk::DescriptorSetLayout,
    pub pool: vk::DescriptorPool,
    pub desc_set: vk::DescriptorSet,
    pub sampler: vk::Sampler,
    pub pipe_layout: vk::PipelineLayout,
    pub pipeline: vk::Pipeline,
}

impl Sprite2dGpuPipe {
    #[allow(unsafe_code)]
    pub fn create(ctx: &VkContext, shaders: &ShaderBinaryPair) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let bindings = [vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
        let set_layout = unsafe {
            dev.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let pool_sizes = [vk::DescriptorPoolSize {
            ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
        }];
        let pool = unsafe {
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
                    .descriptor_pool(pool)
                    .set_layouts(&[set_layout]),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];

        let sampler = unsafe {
            dev.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let push_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(std::mem::size_of::<Sprite2dPushConstants>() as u32)];
        let pipe_layout = unsafe {
            dev.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[set_layout])
                    .push_constant_ranges(&push_range),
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
            .stride(std::mem::size_of::<Sprite2dVertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attrs = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(offset_of!(Sprite2dVertex, position) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32_SFLOAT)
                .offset(offset_of!(Sprite2dVertex, uv) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(2)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(offset_of!(Sprite2dVertex, color) as u32),
        ];
        let pipeline = build_overlay_pipeline(
            dev,
            pipe_layout,
            &stages,
            &binding,
            &attrs,
            vk::PrimitiveTopology::TRIANGLE_LIST,
        )?;
        unsafe {
            dev.destroy_shader_module(vs_mod, None);
            dev.destroy_shader_module(fs_mod, None);
        }
        Ok(Self {
            set_layout,
            pool,
            desc_set,
            sampler,
            pipe_layout,
            pipeline,
        })
    }

    pub fn bind_atlas(&self, dev: &ash::Device, view: vk::ImageView) {
        write_sampled(dev, self.desc_set, 0, self.sampler, view);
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
            if self.sampler != vk::Sampler::null() {
                dev.destroy_sampler(self.sampler, None);
                self.sampler = vk::Sampler::null();
            }
            if self.pool != vk::DescriptorPool::null() {
                dev.destroy_descriptor_pool(self.pool, None);
                self.pool = vk::DescriptorPool::null();
            }
            if self.set_layout != vk::DescriptorSetLayout::null() {
                dev.destroy_descriptor_set_layout(self.set_layout, None);
                self.set_layout = vk::DescriptorSetLayout::null();
            }
        }
    }
}

/// Graphics pipeline for `debug_wire.slang` (`LINE_LIST`, native `1.0x`).
pub struct DebugWireGpuPipe {
    pub pipe_layout: vk::PipelineLayout,
    pub pipeline: vk::Pipeline,
}

impl DebugWireGpuPipe {
    #[allow(unsafe_code)]
    pub fn create(dev: &ash::Device, shaders: &ShaderBinaryPair) -> Result<Self, RenderError> {
        let push_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX)
            .offset(0)
            .size(std::mem::size_of::<DebugWirePushConstants>() as u32)];
        let pipe_layout = unsafe {
            dev.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push_range),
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
            .stride(std::mem::size_of::<DebugWireVertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attrs = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(offset_of!(DebugWireVertex, position) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(offset_of!(DebugWireVertex, color_rgba) as u32),
        ];
        let pipeline = build_overlay_pipeline(
            dev,
            pipe_layout,
            &stages,
            &binding,
            &attrs,
            vk::PrimitiveTopology::LINE_LIST,
        )?;
        unsafe {
            dev.destroy_shader_module(vs_mod, None);
            dev.destroy_shader_module(fs_mod, None);
        }
        Ok(Self {
            pipe_layout,
            pipeline,
        })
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
        }
    }
}

#[allow(unsafe_code)]
fn build_overlay_pipeline(
    dev: &ash::Device,
    pipe_layout: vk::PipelineLayout,
    stages: &[vk::PipelineShaderStageCreateInfo<'_>],
    binding: &[vk::VertexInputBindingDescription],
    attrs: &[vk::VertexInputAttributeDescription],
    topology: vk::PrimitiveTopology,
) -> Result<vk::Pipeline, RenderError> {
    let vi = vk::PipelineVertexInputStateCreateInfo::default()
        .vertex_binding_descriptions(binding)
        .vertex_attribute_descriptions(attrs);
    let ia = vk::PipelineInputAssemblyStateCreateInfo::default().topology(topology);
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
        .depth_test_enable(false)
        .depth_write_enable(false);
    let blends = [vk::PipelineColorBlendAttachmentState::default()
        .color_write_mask(vk::ColorComponentFlags::RGBA)
        .blend_enable(true)
        .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
        .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .color_blend_op(vk::BlendOp::ADD)
        .src_alpha_blend_factor(vk::BlendFactor::ONE)
        .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .alpha_blend_op(vk::BlendOp::ADD)];
    let cb = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends);
    let dyn_s = vk::PipelineDynamicStateCreateInfo::default()
        .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
    let color_fmts = [vk::Format::R8G8B8A8_UNORM];
    let mut rendering =
        vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&color_fmts);
    let gp = [vk::GraphicsPipelineCreateInfo::default()
        .stages(stages)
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
    Ok(res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0])
}
