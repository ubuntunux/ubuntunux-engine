use crate::rhi::{RenderError, ShaderBinaryPair, StaticVertex};
use ash::vk;
use std::ffi::CString;
use std::mem::offset_of;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct CameraUniformData {
    pub view_proj_cam_rel: [[f32; 4]; 4],
    pub view_cam_rel: [[f32; 4]; 4],
    pub sun_dir_intensity: [f32; 4],
    pub camera_world_pos_pad: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct DrawPushConstants {
    pub camera_relative_model: [[f32; 4]; 4],
    pub base_color_factor: [f32; 4],
    pub pbr_params: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<DrawPushConstants>() == 96);

/// Vulkan 1.3 `DynamicRendering` graphics pipeline for `static_pbr.slang`.
pub struct StaticPbrPipeline {
    pub descriptor_set_layout: vk::DescriptorSetLayout,
    pub descriptor_pool: vk::DescriptorPool,
    pub pipeline_layout: vk::PipelineLayout,
    pub pipeline: vk::Pipeline,
    pub sampler: vk::Sampler,
    pub mip_lod_bias: f32,
}

impl StaticPbrPipeline {
    #[allow(unsafe_code)]
    pub fn create(
        device: &ash::Device,
        shaders: &ShaderBinaryPair,
        color_format: vk::Format,
        depth_format: vk::Format,
        max_descriptor_sets: u32,
    ) -> Result<Self, RenderError> {
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let set_layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: Valid logical device and bindings slice.
        let descriptor_set_layout =
            unsafe { device.create_descriptor_set_layout(&set_layout_info, None) }
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let pool_sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: max_descriptor_sets,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                descriptor_count: max_descriptor_sets,
            },
        ];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET)
            .max_sets(max_descriptor_sets)
            .pool_sizes(&pool_sizes);
        let descriptor_pool = unsafe { device.create_descriptor_pool(&pool_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let push_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(std::mem::size_of::<DrawPushConstants>() as u32)];
        let set_layouts = [descriptor_set_layout];
        let layout_info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(&set_layouts)
            .push_constant_ranges(&push_range);
        let pipeline_layout = unsafe { device.create_pipeline_layout(&layout_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let vs_module = create_shader_module(device, &shaders.vertex_spirv)?;
        let fs_module = create_shader_module(device, &shaders.fragment_spirv)?;
        let vs_entry = CString::new(shaders.vertex_entry.as_str())
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let fs_entry = CString::new(shaders.fragment_entry.as_str())
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vs_module)
                .name(&vs_entry),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fs_module)
                .name(&fs_entry),
        ];

        let binding_desc = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(StaticVertex::BYTE_SIZE as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attr_descs = [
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
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&binding_desc)
            .vertex_attribute_descriptions(&attr_descs);

        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);

        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);

        // Matches `RustEngine3D`: LH Y-Up, Y-flipped projection, CLOCKWISE front faces.
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::BACK)
            .front_face(vk::FrontFace::CLOCKWISE)
            .line_width(1.0);

        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);

        // Reversed-Z depth test (`near -> 1.0`, `far -> 0.0`).
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(true)
            .depth_compare_op(vk::CompareOp::GREATER_OR_EQUAL);

        let color_blend_attachments = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(false)];
        let color_blend =
            vk::PipelineColorBlendStateCreateInfo::default().attachments(&color_blend_attachments);

        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic_state =
            vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);

        let color_formats = [color_format];
        let mut rendering_info = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&color_formats)
            .depth_attachment_format(depth_format);

        let gp_info = [vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport_state)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth_stencil)
            .color_blend_state(&color_blend)
            .dynamic_state(&dynamic_state)
            .layout(pipeline_layout)
            .push_next(&mut rendering_info)];

        // SAFETY: All create-info pointers live across the call.
        let pipeline_res =
            unsafe { device.create_graphics_pipelines(vk::PipelineCache::null(), &gp_info, None) };
        unsafe {
            device.destroy_shader_module(vs_module, None);
            device.destroy_shader_module(fs_module, None);
        }
        let pipeline = pipeline_res
            .map_err(|(_, err)| RenderError::Vulkan(format!("pipeline creation failed: {err}")))?
            [0];

        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::REPEAT)
            .address_mode_v(vk::SamplerAddressMode::REPEAT)
            .address_mode_w(vk::SamplerAddressMode::REPEAT)
            .min_lod(0.0)
            .max_lod(vk::LOD_CLAMP_NONE);
        let sampler = unsafe { device.create_sampler(&sampler_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        Ok(Self {
            descriptor_set_layout,
            descriptor_pool,
            pipeline_layout,
            pipeline,
            sampler,
            mip_lod_bias: 0.0,
        })
    }

    #[allow(unsafe_code)]
    pub fn set_mip_lod_bias(
        &mut self,
        device: &ash::Device,
        bias: f32,
    ) -> Result<bool, RenderError> {
        let clamped = bias.clamp(-4.0, 0.0);
        if (self.mip_lod_bias - clamped).abs() < 1e-4 {
            return Ok(false);
        }
        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::REPEAT)
            .address_mode_v(vk::SamplerAddressMode::REPEAT)
            .address_mode_w(vk::SamplerAddressMode::REPEAT)
            .mip_lod_bias(clamped)
            .min_lod(0.0)
            .max_lod(vk::LOD_CLAMP_NONE);
        let new_sampler = unsafe { device.create_sampler(&sampler_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let old = std::mem::replace(&mut self.sampler, new_sampler);
        if old != vk::Sampler::null() {
            unsafe { device.destroy_sampler(old, None) };
        }
        self.mip_lod_bias = clamped;
        Ok(true)
    }

    #[allow(unsafe_code)]
    pub fn allocate_and_write_set(
        &self,
        device: &ash::Device,
        camera_ubo: vk::Buffer,
        albedo_view: vk::ImageView,
    ) -> Result<vk::DescriptorSet, RenderError> {
        let layouts = [self.descriptor_set_layout];
        let alloc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.descriptor_pool)
            .set_layouts(&layouts);
        // SAFETY: Valid pool and layout.
        let set = unsafe { device.allocate_descriptor_sets(&alloc) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?[0];

        let ubo_info = [vk::DescriptorBufferInfo::default()
            .buffer(camera_ubo)
            .offset(0)
            .range(std::mem::size_of::<CameraUniformData>() as vk::DeviceSize)];
        let img_info = [vk::DescriptorImageInfo::default()
            .sampler(self.sampler)
            .image_view(albedo_view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(&ubo_info),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&img_info),
        ];
        unsafe { device.update_descriptor_sets(&writes, &[]) };
        Ok(set)
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, device: &ash::Device) {
        // SAFETY: Device is idle before teardown.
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

#[allow(unsafe_code)]
pub(crate) fn create_shader_module(
    device: &ash::Device,
    words: &[u32],
) -> Result<vk::ShaderModule, RenderError> {
    let info = vk::ShaderModuleCreateInfo::default().code(words);
    // SAFETY: Valid SPIR-V word slice.
    unsafe { device.create_shader_module(&info, None) }
        .map_err(|err| RenderError::Vulkan(format!("vkCreateShaderModule failed: {err}")))
}
