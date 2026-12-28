//! Vulkan 1.3 command recording helpers for `NativeOverlayPass` (`Phase 7-F`).

use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{GBufferPushConstants, GlobalBindlessTable, as_pod_bytes};
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::gbuffer_targets::{GBufferPipeline, GBufferTargets};
use crate::rhi_vk::overlay_setup::{
    DebugWireGpuPipe, DebugWirePushConstants, Sprite2dGpuPipe, Sprite2dPushConstants,
    screen_ortho_vk,
};
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_scene_3d(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    targets: &GBufferTargets,
    gbuf_pipe: &GBufferPipeline,
    bindless: &GlobalBindlessTable,
    arena: &GeometryArena,
    int_w: u32,
    int_h: u32,
    draws: &[(MeshArenaSlice, u32)],
) {
    for img in [
        targets.rt0_albedo.image,
        targets.rt1_material.image,
        targets.rt2_normal.image,
        targets.rt3_velocity.image,
    ] {
        barrier_color(
            d,
            cmd,
            img,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
        );
    }
    cmd_image_barrier2_ex(
        d,
        cmd,
        targets.depth.image,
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
    let clr = |v, rgba| {
        vk::RenderingAttachmentInfo::default()
            .image_view(v)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                color: vk::ClearColorValue { float32: rgba },
            })
    };
    let atts = [
        clr(targets.rt0_albedo.view, [0.16, 0.22, 0.34, 1.0]),
        clr(targets.rt1_material.view, [0.5, 0.0, 0.5, 0.5]),
        clr(targets.rt2_normal.view, [0.5, 1.0, 0.5, 0.0]),
        clr(targets.rt3_velocity.view, [0.0, 0.0, 0.0, 0.0]),
    ];
    let d_att = vk::RenderingAttachmentInfo::default()
        .image_view(targets.depth.view)
        .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 0.0,
                stencil: 0,
            },
        });
    let extent = vk::Extent2D {
        width: int_w,
        height: int_h,
    };
    let r_info = vk::RenderingInfo::default()
        .render_area(vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent,
        })
        .layer_count(1)
        .color_attachments(&atts)
        .depth_attachment(&d_att);
    let pc = GBufferPushConstants {
        archetype_flags: 0,
        frame_index: 0,
        dither_override: 0.0,
        pad: 0.0,
    };
    let vp = [vk::Viewport {
        x: 0.0,
        y: 0.0,
        width: int_w as f32,
        height: int_h as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    }];
    let sc = [vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent,
    }];
    unsafe {
        d.cmd_begin_rendering(cmd, &r_info);
        d.cmd_set_viewport(cmd, 0, &vp);
        d.cmd_set_scissor(cmd, 0, &sc);
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, gbuf_pipe.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::GRAPHICS,
            gbuf_pipe.pipeline_layout,
            0,
            &[bindless.descriptor_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            gbuf_pipe.pipeline_layout,
            vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
            0,
            as_pod_bytes(std::slice::from_ref(&pc)),
        );
        d.cmd_bind_vertex_buffers(cmd, 0, &[arena.vertex_buffer.buffer], &[0]);
        d.cmd_bind_index_buffer(cmd, arena.index_buffer.buffer, 0, vk::IndexType::UINT32);
        for &(sl, idx) in draws {
            d.cmd_draw_indexed(
                cmd,
                sl.index_count,
                1,
                sl.first_index,
                sl.vertex_offset,
                idx,
            );
        }
        d.cmd_end_rendering(cmd);
    }
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_blit_to_display(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    src_img: vk::Image,
    dst_img: vk::Image,
    int_w: u32,
    int_h: u32,
    disp_w: u32,
    disp_h: u32,
) {
    barrier_color(
        d,
        cmd,
        src_img,
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::AccessFlags2::TRANSFER_READ,
        vk::PipelineStageFlags2::TRANSFER,
    );
    barrier_color(
        d,
        cmd,
        dst_img,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::AccessFlags2::TRANSFER_WRITE,
        vk::PipelineStageFlags2::TRANSFER,
    );
    let region = vk::ImageBlit {
        src_subresource: vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        },
        src_offsets: [
            vk::Offset3D::default(),
            vk::Offset3D {
                x: int_w as i32,
                y: int_h as i32,
                z: 1,
            },
        ],
        dst_subresource: vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        },
        dst_offsets: [
            vk::Offset3D::default(),
            vk::Offset3D {
                x: disp_w as i32,
                y: disp_h as i32,
                z: 1,
            },
        ],
    };
    unsafe {
        d.cmd_blit_image(
            cmd,
            src_img,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            dst_img,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[region],
            vk::Filter::LINEAR,
        );
    }
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_debug_wire(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    wire_pipe: &DebugWireGpuPipe,
    display_view: vk::ImageView,
    disp_w: u32,
    disp_h: u32,
    vbuf: vk::Buffer,
    vert_count: u32,
    view_proj_cam_rel: [[f32; 4]; 4],
) {
    let extent = vk::Extent2D {
        width: disp_w,
        height: disp_h,
    };
    let att = [vk::RenderingAttachmentInfo::default()
        .image_view(display_view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::LOAD)
        .store_op(vk::AttachmentStoreOp::STORE)];
    let info = vk::RenderingInfo::default()
        .render_area(vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent,
        })
        .layer_count(1)
        .color_attachments(&att);
    let vp = [vk::Viewport {
        x: 0.0,
        y: 0.0,
        width: disp_w as f32,
        height: disp_h as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    }];
    let sc = [vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent,
    }];
    let pc = DebugWirePushConstants { view_proj_cam_rel };
    unsafe {
        d.cmd_begin_rendering(cmd, &info);
        d.cmd_set_viewport(cmd, 0, &vp);
        d.cmd_set_scissor(cmd, 0, &sc);
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, wire_pipe.pipeline);
        d.cmd_push_constants(
            cmd,
            wire_pipe.pipe_layout,
            vk::ShaderStageFlags::VERTEX,
            0,
            as_pod_bytes(std::slice::from_ref(&pc)),
        );
        d.cmd_bind_vertex_buffers(cmd, 0, &[vbuf], &[0]);
        d.cmd_draw(cmd, vert_count, 1, 0, 0);
        d.cmd_end_rendering(cmd);
    }
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_ui_overlay(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    sprite_pipe: &Sprite2dGpuPipe,
    display_view: vk::ImageView,
    disp_w: u32,
    disp_h: u32,
    vbuf: vk::Buffer,
    ibuf: vk::Buffer,
    idx_count: u32,
) {
    let extent = vk::Extent2D {
        width: disp_w,
        height: disp_h,
    };
    let att = [vk::RenderingAttachmentInfo::default()
        .image_view(display_view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::LOAD)
        .store_op(vk::AttachmentStoreOp::STORE)];
    let info = vk::RenderingInfo::default()
        .render_area(vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent,
        })
        .layer_count(1)
        .color_attachments(&att);
    let vp = [vk::Viewport {
        x: 0.0,
        y: 0.0,
        width: disp_w as f32,
        height: disp_h as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    }];
    let sc = [vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent,
    }];
    let pc = Sprite2dPushConstants {
        ortho_view_proj: screen_ortho_vk(disp_w as f32, disp_h as f32),
        tint_rgba: [1.0, 1.0, 1.0, 1.0],
        snap_params: [
            1.0,
            0.01,
            1.0 / disp_w.max(1) as f32,
            1.0 / disp_h.max(1) as f32,
        ],
    };
    unsafe {
        d.cmd_begin_rendering(cmd, &info);
        d.cmd_set_viewport(cmd, 0, &vp);
        d.cmd_set_scissor(cmd, 0, &sc);
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, sprite_pipe.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::GRAPHICS,
            sprite_pipe.pipe_layout,
            0,
            &[sprite_pipe.desc_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            sprite_pipe.pipe_layout,
            vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
            0,
            as_pod_bytes(std::slice::from_ref(&pc)),
        );
        d.cmd_bind_vertex_buffers(cmd, 0, &[vbuf], &[0]);
        d.cmd_bind_index_buffer(cmd, ibuf, 0, vk::IndexType::UINT32);
        d.cmd_draw_indexed(cmd, idx_count, 1, 0, 0, 0);
        d.cmd_end_rendering(cmd);
    }
}
