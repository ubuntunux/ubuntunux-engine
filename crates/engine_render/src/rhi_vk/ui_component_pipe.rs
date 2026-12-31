//! Native `1.0x` Componentized UI Pipeline (`shaders/slang/passes/ui_component.slang`).
//! Supports rounded SDF boxes, border stroke, parent clip rect, 3/9-slice, and perceptual font alpha.

use crate::procedural::build_solid_rgba_texture;
use crate::rhi::{RenderError, ShaderBinaryPair};
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::overlay_setup::screen_ortho_vk;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::ss_gi_pass::write_sampled;
use crate::sprite2d::Sprite2dVertex;
use ash::vk;
use std::ffi::CString;
use std::mem::offset_of;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct UiComponentPushConstants {
    pub ortho_view_proj: [[f32; 4]; 4],
    pub clip_rect: [f32; 4],
    pub widget_rect: [f32; 4],
    pub slice_border: [f32; 4],
    pub style_params: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<UiComponentPushConstants>() == 128);

/// Renderer-side styled UI quad matching `ui_component.slang`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyledUiQuadGpu {
    pub rect_xywh: [f32; 4],
    pub clip_rect_xyxy: [f32; 4],
    pub slice_border_lrtb: [f32; 4],
    pub uv_rect: [f32; 4],
    pub color_rgba: [f32; 4],
    pub corner_radius_px: f32,
    pub border_width_px: f32,
    pub mode: u32,
    pub layer: i32,
}

pub struct UiComponentGpuPipe {
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    desc_set: vk::DescriptorSet,
    sampler: vk::Sampler,
    white_tex: GpuImage,
    pipe_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    quad_vbo: GpuBuffer,
    quad_ibo: GpuBuffer,
}

impl UiComponentGpuPipe {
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
        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&[vk::DescriptorPoolSize {
                        ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                        descriptor_count: 1,
                    }]),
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
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let white_tex = GpuImage::upload_texture(ctx, &build_solid_rgba_texture([255; 4]))?;
        write_sampled(dev, desc_set, 0, sampler, white_tex.view);

        let push = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(128)];
        let pipe_layout = unsafe {
            dev.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&[set_layout])
                    .push_constant_ranges(&push),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let vs = create_shader_module(dev, &shaders.vertex_spirv)?;
        let fs = create_shader_module(dev, &shaders.fragment_spirv)?;
        let ve = CString::new(shaders.vertex_entry.as_str())
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let fe = CString::new(shaders.fragment_entry.as_str())
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vs)
                .name(&ve),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fs)
                .name(&fe),
        ];
        let v_bind = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<Sprite2dVertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let v_attr = [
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
        let vi = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&v_bind)
            .vertex_attribute_descriptions(&v_attr);
        let ia = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let vp = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let rs = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .line_width(1.0);
        let ms = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let ds = vk::PipelineDepthStencilStateCreateInfo::default();
        let blend_att = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let cb = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_att);
        let dyn_st = vk::PipelineDynamicStateCreateInfo::default()
            .dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let color_fmts = [vk::Format::R8G8B8A8_UNORM];
        let mut rendering =
            vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&color_fmts);
        let info = [vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vi)
            .input_assembly_state(&ia)
            .viewport_state(&vp)
            .rasterization_state(&rs)
            .multisample_state(&ms)
            .depth_stencil_state(&ds)
            .color_blend_state(&cb)
            .dynamic_state(&dyn_st)
            .layout(pipe_layout)
            .push_next(&mut rendering)];
        let res = unsafe { dev.create_graphics_pipelines(vk::PipelineCache::null(), &info, None) };
        unsafe {
            dev.destroy_shader_module(vs, None);
            dev.destroy_shader_module(fs, None);
        }
        let pipeline = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];

        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let quad_vbo = GpuBuffer::create(
            ctx,
            (256 * 4 * std::mem::size_of::<Sprite2dVertex>()) as u64,
            vk::BufferUsageFlags::VERTEX_BUFFER,
            host,
        )?;
        let quad_ibo = GpuBuffer::create(
            ctx,
            (256 * 6 * std::mem::size_of::<u32>()) as u64,
            vk::BufferUsageFlags::INDEX_BUFFER,
            host,
        )?;

        Ok(Self {
            set_layout,
            pool,
            desc_set,
            sampler,
            white_tex,
            pipe_layout,
            pipeline,
            quad_vbo,
            quad_ibo,
        })
    }

    pub fn upload_quads(
        &self,
        dev: &ash::Device,
        quads: &[StyledUiQuadGpu],
    ) -> Result<usize, RenderError> {
        let count = quads.len().min(256);
        if count == 0 {
            return Ok(0);
        }
        let mut verts = Vec::with_capacity(count * 4);
        let mut indices = Vec::with_capacity(count * 6);
        for (i, q) in quads.iter().take(count).enumerate() {
            let [x, y, w, h] = q.rect_xywh;
            let [u0, v0, u1, v1] = q.uv_rect;
            let base = (i * 4) as u32;
            verts.push(Sprite2dVertex {
                position: [x, y, 0.0],
                uv: [u0, v0],
                color: q.color_rgba,
            });
            verts.push(Sprite2dVertex {
                position: [x + w, y, 0.0],
                uv: [u1, v0],
                color: q.color_rgba,
            });
            verts.push(Sprite2dVertex {
                position: [x + w, y + h, 0.0],
                uv: [u1, v1],
                color: q.color_rgba,
            });
            verts.push(Sprite2dVertex {
                position: [x, y + h, 0.0],
                uv: [u0, v1],
                color: q.color_rgba,
            });
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        self.quad_vbo.write_bytes(dev, as_pod_bytes(&verts))?;
        self.quad_ibo.write_bytes(dev, as_pod_bytes(&indices))?;
        Ok(count)
    }

    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub fn record(
        &self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        target_view: vk::ImageView,
        disp_w: u32,
        disp_h: u32,
        quads: &[StyledUiQuadGpu],
    ) {
        let count = quads.len().min(256);
        if count == 0 {
            return;
        }
        let att = [vk::RenderingAttachmentInfo::default()
            .image_view(target_view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let ext = vk::Extent2D {
            width: disp_w,
            height: disp_h,
        };
        let ri = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent: ext,
            })
            .layer_count(1)
            .color_attachments(&att);
        let ortho = screen_ortho_vk(disp_w as f32, disp_h as f32);
        unsafe {
            d.cmd_begin_rendering(cmd, &ri);
            d.cmd_set_viewport(
                cmd,
                0,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: disp_w as f32,
                    height: disp_h as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            d.cmd_set_scissor(
                cmd,
                0,
                &[vk::Rect2D {
                    offset: vk::Offset2D::default(),
                    extent: ext,
                }],
            );
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipe_layout,
                0,
                &[self.desc_set],
                &[],
            );
            d.cmd_bind_vertex_buffers(cmd, 0, &[self.quad_vbo.buffer], &[0]);
            d.cmd_bind_index_buffer(cmd, self.quad_ibo.buffer, 0, vk::IndexType::UINT32);
            for (i, q) in quads.iter().take(count).enumerate() {
                let pc = UiComponentPushConstants {
                    ortho_view_proj: ortho,
                    clip_rect: q.clip_rect_xyxy,
                    widget_rect: q.rect_xywh,
                    slice_border: q.slice_border_lrtb,
                    style_params: [q.corner_radius_px, q.border_width_px, q.mode as f32, 1.0],
                };
                d.cmd_push_constants(
                    cmd,
                    self.pipe_layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    as_pod_bytes(std::slice::from_ref(&pc)),
                );
                d.cmd_draw_indexed(cmd, 6, 1, (i * 6) as u32, 0, 0);
            }
            d.cmd_end_rendering(cmd);
        }
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, dev: &ash::Device) {
        self.quad_ibo.destroy(dev);
        self.quad_vbo.destroy(dev);
        self.white_tex.destroy(dev);
        unsafe {
            dev.destroy_pipeline(self.pipeline, None);
            dev.destroy_pipeline_layout(self.pipe_layout, None);
            dev.destroy_sampler(self.sampler, None);
            dev.destroy_descriptor_pool(self.pool, None);
            dev.destroy_descriptor_set_layout(self.set_layout, None);
        }
    }
}
