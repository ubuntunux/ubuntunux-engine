//! 4-MRT G-Buffer targets, `DynamicRendering` pipeline, and AOV readback decoders (`Phase 7-B`).

use crate::rhi::{RenderError, ShaderBinaryPair, StaticVertex};
use crate::rhi_vk::bindless::GBufferPushConstants;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use std::ffi::CString;
use std::mem::offset_of;

/// 4-MRT G-Buffer + Reversed-Z depth attachments at `InternalRenderExtent`.
pub struct GBufferTargets {
    pub width: u32,
    pub height: u32,
    pub rt0_albedo: GpuImage,
    pub rt1_material: GpuImage,
    pub rt2_normal: GpuImage,
    pub rt3_velocity: GpuImage,
    pub depth: GpuImage,
}

impl GBufferTargets {
    pub fn create(ctx: &VkContext, width: u32, height: u32) -> Result<Self, RenderError> {
        let rt_usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC;
        let rt_storage_usage = rt_usage | vk::ImageUsageFlags::STORAGE;
        let rt0_albedo = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::R8G8B8A8_UNORM,
            rt_storage_usage,
            vk::ImageAspectFlags::COLOR,
        )?;
        let rt1_material = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::R8G8B8A8_UNORM,
            rt_storage_usage,
            vk::ImageAspectFlags::COLOR,
        )?;
        let rt2_normal = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::R8G8B8A8_UNORM,
            rt_usage,
            vk::ImageAspectFlags::COLOR,
        )?;
        let rt3_velocity = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::R16G16_SFLOAT,
            rt_usage,
            vk::ImageAspectFlags::COLOR,
        )?;
        let depth = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::D32_SFLOAT,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC,
            vk::ImageAspectFlags::DEPTH,
        )?;
        Ok(Self {
            width,
            height,
            rt0_albedo,
            rt1_material,
            rt2_normal,
            rt3_velocity,
            depth,
        })
    }

    pub fn destroy(&mut self, device: &ash::Device) {
        self.rt0_albedo.destroy(device);
        self.rt1_material.destroy(device);
        self.rt2_normal.destroy(device);
        self.rt3_velocity.destroy(device);
        self.depth.destroy(device);
    }
}

pub struct GBufferPipeline {
    pub pipeline_layout: vk::PipelineLayout,
    pub pipeline: vk::Pipeline,
}

impl GBufferPipeline {
    #[allow(unsafe_code)]
    pub fn create(
        device: &ash::Device,
        bindless_layout: vk::DescriptorSetLayout,
        shaders: &ShaderBinaryPair,
    ) -> Result<Self, RenderError> {
        Self::create_with_cull_mode(device, bindless_layout, shaders, vk::CullModeFlags::BACK)
    }

    #[allow(unsafe_code)]
    pub fn create_with_cull_mode(
        device: &ash::Device,
        bindless_layout: vk::DescriptorSetLayout,
        shaders: &ShaderBinaryPair,
        cull_mode: vk::CullModeFlags,
    ) -> Result<Self, RenderError> {
        Self::create_static_attrs(device, bindless_layout, shaders, cull_mode, 3)
    }

    #[allow(unsafe_code)]
    pub fn create_static_attrs(
        device: &ash::Device,
        bindless_layout: vk::DescriptorSetLayout,
        shaders: &ShaderBinaryPair,
        cull_mode: vk::CullModeFlags,
        attr_count: usize,
    ) -> Result<Self, RenderError> {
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
            vk::VertexInputAttributeDescription::default()
                .location(3)
                .binding(0)
                .format(vk::Format::R32G32B32A32_SFLOAT)
                .offset(offset_of!(StaticVertex, tangent) as u32),
        ];
        Self::create_internal(
            device,
            bindless_layout,
            shaders,
            &binding,
            &attrs[..attr_count.clamp(1, 4)],
            cull_mode,
        )
    }

    #[allow(unsafe_code)]
    pub fn create_skinned(
        device: &ash::Device,
        bindless_layout: vk::DescriptorSetLayout,
        shaders: &ShaderBinaryPair,
    ) -> Result<Self, RenderError> {
        use crate::assets_skinned::SkinnedVertex;
        let binding = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<SkinnedVertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attrs = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(offset_of!(SkinnedVertex, position) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(offset_of!(SkinnedVertex, normal) as u32),
            vk::VertexInputAttributeDescription::default()
                .location(2)
                .binding(0)
                .format(vk::Format::R32G32_SFLOAT)
                .offset(offset_of!(SkinnedVertex, uv) as u32),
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
        Self::create_internal(
            device,
            bindless_layout,
            shaders,
            &binding,
            &attrs,
            vk::CullModeFlags::BACK,
        )
    }

    #[allow(unsafe_code)]
    fn create_internal(
        device: &ash::Device,
        bindless_layout: vk::DescriptorSetLayout,
        shaders: &ShaderBinaryPair,
        binding: &[vk::VertexInputBindingDescription],
        attrs: &[vk::VertexInputAttributeDescription],
        cull_mode: vk::CullModeFlags,
    ) -> Result<Self, RenderError> {
        let push_range = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(std::mem::size_of::<GBufferPushConstants>() as u32)];
        let pipeline_layout = unsafe {
            device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[bindless_layout])
                    .push_constant_ranges(&push_range),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let vs_mod = create_shader_module(device, &shaders.vertex_spirv)?;
        let fs_mod = create_shader_module(device, &shaders.fragment_spirv)?;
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

        let vi = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(binding)
            .vertex_attribute_descriptions(attrs);
        let ia = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let vp = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(cull_mode)
            .front_face(vk::FrontFace::CLOCKWISE)
            .line_width(1.0);
        let ms = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let ds = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(true)
            .depth_compare_op(vk::CompareOp::GREATER_OR_EQUAL);
        let blends = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(false); 4];
        let cb = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends);
        let dyn_states = vk::PipelineDynamicStateCreateInfo::default()
            .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let color_fmts = [
            vk::Format::R8G8B8A8_UNORM,
            vk::Format::R8G8B8A8_UNORM,
            vk::Format::R8G8B8A8_UNORM,
            vk::Format::R16G16_SFLOAT,
        ];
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
            .layout(pipeline_layout)
            .push_next(&mut rendering)];

        let res = unsafe { device.create_graphics_pipelines(vk::PipelineCache::null(), &gp, None) };
        unsafe {
            device.destroy_shader_module(vs_mod, None);
            device.destroy_shader_module(fs_mod, None);
        }
        let pipeline = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];
        Ok(Self {
            pipeline_layout,
            pipeline,
        })
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, device: &ash::Device) {
        unsafe {
            if self.pipeline != vk::Pipeline::null() {
                device.destroy_pipeline(self.pipeline, None);
                self.pipeline = vk::Pipeline::null();
            }
            if self.pipeline_layout != vk::PipelineLayout::null() {
                device.destroy_pipeline_layout(self.pipeline_layout, None);
                self.pipeline_layout = vk::PipelineLayout::null();
            }
        }
    }
}

#[allow(unsafe_code)]
pub(crate) fn readback_image_bytes(
    ctx: &VkContext,
    image: vk::Image,
    w: u32,
    h: u32,
    bpp: u64,
    src_layout: vk::ImageLayout,
) -> Result<Vec<u8>, RenderError> {
    let byte_len = (w as u64) * (h as u64) * bpp;
    let mut buf = GpuBuffer::create(
        ctx,
        byte_len,
        vk::BufferUsageFlags::TRANSFER_DST,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
    )?;
    ctx.submit_one_shot(|d, cmd| {
        cmd_image_barrier2_ex(
            d,
            cmd,
            image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            src_layout,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_READ,
        );
        unsafe {
            d.cmd_copy_image_to_buffer(
                cmd,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buf.buffer,
                &[vk::BufferImageCopy {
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
                        width: w,
                        height: h,
                        depth: 1,
                    },
                }],
            );
        }
        cmd_image_barrier2_ex(
            d,
            cmd,
            image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            src_layout,
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_READ,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
        );
    })?;
    let mut out = vec![0u8; byte_len as usize];
    buf.read_bytes(&ctx.device, &mut out)?;
    buf.destroy(&ctx.device);
    Ok(out)
}

fn f16_to_f32(h: u16) -> f32 {
    let s = ((h >> 15) & 1) as u32;
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x03ff) as u32;
    let bits = if e == 0 {
        if m == 0 {
            s << 31
        } else {
            let mut mm = m;
            let mut ee = -14i32;
            while (mm & 0x0400) == 0 {
                mm <<= 1;
                ee -= 1;
            }
            mm &= 0x03ff;
            (s << 31) | (((ee + 127) as u32) << 23) | (mm << 13)
        }
    } else if e == 31 {
        (s << 31) | (0xff << 23) | (m << 13)
    } else {
        (s << 31) | (((e - 15 + 127) as u32) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}

pub(crate) fn decode_velocity_rg16f_to_rgba8(raw: &[u8]) -> (Vec<u8>, usize, f32) {
    let mut rgba = Vec::with_capacity(raw.len());
    let mut non_zero = 0usize;
    let mut max_mag = 0.0_f32;
    for px in raw.chunks_exact(4) {
        let vx = f16_to_f32(u16::from_le_bytes([px[0], px[1]]));
        let vy = f16_to_f32(u16::from_le_bytes([px[2], px[3]]));
        let mag = (vx * vx + vy * vy).sqrt();
        if mag > 1e-4 {
            non_zero += 1;
            max_mag = max_mag.max(mag);
        }
        rgba.push((vx * 24.0 * 127.0 + 128.0).clamp(0.0, 255.0) as u8);
        rgba.push((vy * 24.0 * 127.0 + 128.0).clamp(0.0, 255.0) as u8);
        rgba.push((mag * 48.0 * 255.0).clamp(0.0, 255.0) as u8);
        rgba.push(255);
    }
    (rgba, non_zero, max_mag)
}

pub(crate) fn decode_r32f_to_rgba8(raw: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(raw.len());
    for px in raw.chunks_exact(4) {
        let z = f32::from_le_bytes([px[0], px[1], px[2], px[3]]).clamp(0.0, 1.0);
        let v = (z.powf(0.35) * 255.0).clamp(0.0, 255.0) as u8;
        rgba.extend_from_slice(&[v, v, v, 255]);
    }
    rgba
}
