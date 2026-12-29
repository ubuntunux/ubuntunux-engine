//! 6-Archetype G-Buffer DynamicRendering recording (Pass-1 clear + Pass-2 load).

use crate::rhi_vk::arena::GeometryArena;
use crate::rhi_vk::bindless::{GBufferPushConstants, GlobalBindlessTable, as_pod_bytes};
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::full_gfx_config::SurfaceArchetype;
use crate::rhi_vk::gbuffer_targets::{GBufferPipeline, GBufferTargets};
use crate::rhi_vk::skinned_arena::SkinnedGeometryArena;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_gbuffer_6_archetypes(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    gbuffer: &GBufferTargets,
    pipes: &[GBufferPipeline; SurfaceArchetype::GBUFFER_COUNT],
    bindless: &GlobalBindlessTable,
    static_arena: &GeometryArena,
    skinned_arena: &SkinnedGeometryArena,
    indirect_buf: vk::Buffer,
    count_buf: vk::Buffer,
    count_base_offset: u64,
    buckets: &[(u32, u32); SurfaceArchetype::GBUFFER_COUNT],
    use_indirect_count: bool,
    load_existing: bool,
    pc: &GBufferPushConstants,
) {
    if !load_existing {
        for img in [
            gbuffer.rt0_albedo.image,
            gbuffer.rt1_material.image,
            gbuffer.rt2_normal.image,
            gbuffer.rt3_velocity.image,
        ] {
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
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            );
        }
        cmd_image_barrier2_ex(
            d,
            cmd,
            gbuffer.depth.image,
            vk::ImageAspectFlags::DEPTH,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
            vk::PipelineStageFlags2::TOP_OF_PIPE,
            vk::AccessFlags2::NONE,
            vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
        );
    } else {
        for img in [
            gbuffer.rt0_albedo.image,
            gbuffer.rt1_material.image,
            gbuffer.rt2_normal.image,
            gbuffer.rt3_velocity.image,
        ] {
            barrier_color(
                d,
                cmd,
                img,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
            );
        }
        cmd_image_barrier2_ex(
            d,
            cmd,
            gbuffer.depth.image,
            vk::ImageAspectFlags::DEPTH,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
            vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ
                | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
        );
    }

    let load_op = if load_existing {
        vk::AttachmentLoadOp::LOAD
    } else {
        vk::AttachmentLoadOp::CLEAR
    };
    let color_atts = [
        mk_color_att(gbuffer.rt0_albedo.view, load_op, [0.04, 0.06, 0.10, 0.0]),
        mk_color_att(gbuffer.rt1_material.view, load_op, [0.5, 0.0, 0.5, 0.5]),
        mk_color_att(gbuffer.rt2_normal.view, load_op, [0.5, 1.0, 0.5, 0.0]),
        mk_color_att(gbuffer.rt3_velocity.view, load_op, [0.0, 0.0, 0.0, 0.0]),
    ];
    let depth_att = vk::RenderingAttachmentInfo::default()
        .image_view(gbuffer.depth.view)
        .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
        .load_op(load_op)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 0.0,
                stencil: 0,
            },
        });
    let ext = vk::Extent2D {
        width: gbuffer.width,
        height: gbuffer.height,
    };
    let ri = vk::RenderingInfo::default()
        .render_area(vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: ext,
        })
        .layer_count(1)
        .color_attachments(&color_atts)
        .depth_attachment(&depth_att);
    let vp = [vk::Viewport {
        x: 0.0,
        y: 0.0,
        width: gbuffer.width as f32,
        height: gbuffer.height as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    }];
    let sc = [vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent: ext,
    }];
    let stride = std::mem::size_of::<vk::DrawIndexedIndirectCommand>() as u64;
    let pc_bytes = as_pod_bytes(std::slice::from_ref(pc));

    unsafe {
        d.cmd_begin_rendering(cmd, &ri);
        d.cmd_set_viewport(cmd, 0, &vp);
        d.cmd_set_scissor(cmd, 0, &sc);
        for (b, &(base, count)) in buckets.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let pipe = &pipes[b];
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipe.pipeline);
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                pipe.pipeline_layout,
                0,
                &[bindless.descriptor_set],
                &[],
            );
            d.cmd_push_constants(
                cmd,
                pipe.pipeline_layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                pc_bytes,
            );
            if b == SurfaceArchetype::Skinned as usize {
                d.cmd_bind_vertex_buffers(cmd, 0, &[skinned_arena.vertex_buffer.buffer], &[0]);
                d.cmd_bind_index_buffer(
                    cmd,
                    skinned_arena.index_buffer.buffer,
                    0,
                    vk::IndexType::UINT32,
                );
            } else {
                d.cmd_bind_vertex_buffers(cmd, 0, &[static_arena.vertex_buffer.buffer], &[0]);
                d.cmd_bind_index_buffer(
                    cmd,
                    static_arena.index_buffer.buffer,
                    0,
                    vk::IndexType::UINT32,
                );
            }
            let cmd_off = (base as u64) * stride;
            let cnt_off = count_base_offset + (b as u64) * 4;
            if use_indirect_count {
                d.cmd_draw_indexed_indirect_count(
                    cmd,
                    indirect_buf,
                    cmd_off,
                    count_buf,
                    cnt_off,
                    count,
                    stride as u32,
                );
            } else {
                d.cmd_draw_indexed_indirect(cmd, indirect_buf, cmd_off, count, stride as u32);
            }
        }
        d.cmd_end_rendering(cmd);
    }
}

fn mk_color_att(
    view: vk::ImageView,
    load_op: vk::AttachmentLoadOp,
    rgba: [f32; 4],
) -> vk::RenderingAttachmentInfo<'static> {
    vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(load_op)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            color: vk::ClearColorValue { float32: rgba },
        })
}
