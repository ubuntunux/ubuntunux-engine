//! Particle/HDR FX, `1.0x` native overlay, and zero-double-gamma present/readback
//! recording helpers for `FullGraphicsRuntime`.

use crate::passes::{FxTranslucentPushConstants, ParticleSimPushConstants};
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::full_gfx_record::FullGfxRecordArgs;
use crate::rhi_vk::full_gfx_setup::FullGraphicsTargets;
use crate::rhi_vk::full_gfx_types::{FullGfxOutput, is_srgb_format};
use crate::rhi_vk::overlay_record::{record_debug_wire, record_ui_overlay};
use crate::rhi_vk::overlay_setup::{DebugWireGpuPipe, Sprite2dGpuPipe};
use crate::rhi_vk::particles_setup::{FxTranslucentPipe, ParticleComputePipe};
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_particles_and_fx_hdr(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    t: &FullGraphicsTargets,
    particle_pipe: &ParticleComputePipe,
    fx_pipe_hdr: &FxTranslucentPipe,
    particle_vbo: vk::Buffer,
    ribbon_vbo: vk::Buffer,
    args: &FullGfxRecordArgs<'_>,
) {
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;
    let (iw, ih) = (t.int_w, t.int_h);

    if args.particle_count == 0 && args.ribbon_vert_count == 0 {
        barrier_color(
            d,
            cmd,
            t.fx.hdr_internal.image,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            rd,
            comp,
        );
        return;
    }

    if args.particle_count > 0 {
        let p = profiler.begin_pass(d, cmd, "particle_sim_compute");
        let pc = ParticleSimPushConstants {
            cam_right: [args.cam_right[0], args.cam_right[1], args.cam_right[2], 0.0],
            cam_up: [args.cam_up[0], args.cam_up[1], args.cam_up[2], 0.0],
            sim_params: [1.0 / 60.0, -1.6, 0.25, args.time_sec],
            counts: [args.particle_count, 0, 0, 0],
        };
        unsafe {
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, particle_pipe.pipeline);
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                particle_pipe.pipe_layout,
                0,
                &[particle_pipe.desc_set],
                &[],
            );
            d.cmd_push_constants(
                cmd,
                particle_pipe.pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                as_pod_bytes(std::slice::from_ref(&pc)),
            );
            d.cmd_dispatch(cmd, args.particle_count.div_ceil(64).max(1), 1, 1);
            let mb = vk::MemoryBarrier2::default()
                .src_stage_mask(comp)
                .src_access_mask(wr)
                .dst_stage_mask(vk::PipelineStageFlags2::VERTEX_ATTRIBUTE_INPUT)
                .dst_access_mask(vk::AccessFlags2::VERTEX_ATTRIBUTE_READ);
            d.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mb)),
            );
        }
        profiler.end_pass(d, cmd, p);
    }

    barrier_color(
        d,
        cmd,
        t.fx.hdr_internal.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
        vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
    );
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.gbuffer.depth.image,
        vk::ImageAspectFlags::DEPTH,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL,
        comp,
        rd,
        vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
            | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
        vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ,
    );

    let p = profiler.begin_pass(d, cmd, "forward_fx_hdr");
    let ext = vk::Extent2D {
        width: iw,
        height: ih,
    };
    let c_att = [vk::RenderingAttachmentInfo::default()
        .image_view(t.fx.hdr_internal.view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::LOAD)
        .store_op(vk::AttachmentStoreOp::STORE)];
    let d_att = vk::RenderingAttachmentInfo::default()
        .image_view(t.gbuffer.depth.view)
        .image_layout(vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::LOAD)
        .store_op(vk::AttachmentStoreOp::NONE);
    let ri = vk::RenderingInfo::default()
        .render_area(vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: ext,
        })
        .layer_count(1)
        .color_attachments(&c_att)
        .depth_attachment(&d_att);
    let vp = [vk::Viewport {
        x: 0.0,
        y: 0.0,
        width: iw as f32,
        height: ih as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    }];
    let sc = [vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent: ext,
    }];
    let fpc = FxTranslucentPushConstants {
        view_proj_cam_rel: args.view_proj_cam_rel,
    };
    unsafe {
        d.cmd_begin_rendering(cmd, &ri);
        d.cmd_set_viewport(cmd, 0, &vp);
        d.cmd_set_scissor(cmd, 0, &sc);
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, fx_pipe_hdr.pipeline);
        d.cmd_push_constants(
            cmd,
            fx_pipe_hdr.pipe_layout,
            vk::ShaderStageFlags::VERTEX,
            0,
            as_pod_bytes(std::slice::from_ref(&fpc)),
        );
        if args.particle_count > 0 {
            d.cmd_bind_vertex_buffers(cmd, 0, &[particle_vbo], &[0]);
            d.cmd_draw(cmd, args.particle_count * 6, 1, 0, 0);
        }
        if args.ribbon_vert_count > 0 {
            d.cmd_bind_vertex_buffers(cmd, 0, &[ribbon_vbo], &[0]);
            d.cmd_draw(cmd, args.ribbon_vert_count, 1, 0, 0);
        }
        d.cmd_end_rendering(cmd);
    }
    profiler.end_pass(d, cmd, p);

    barrier_color(
        d,
        cmd,
        t.fx.hdr_internal.image,
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.gbuffer.depth.image,
        vk::ImageAspectFlags::DEPTH,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
            | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
        vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ,
        comp,
        rd,
    );
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_overlay_and_present(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    t: &FullGraphicsTargets,
    sprite_pipe: &Sprite2dGpuPipe,
    ui_comp_pipe: &crate::rhi_vk::ui_component_pipe::UiComponentGpuPipe,
    wire_pipe: &DebugWireGpuPipe,
    ui_vbo: vk::Buffer,
    ui_ibo: vk::Buffer,
    wire_vbo: vk::Buffer,
    args: &FullGfxRecordArgs<'_>,
    output: FullGfxOutput,
) {
    let (dw, dh) = (t.disp_w, t.disp_h);
    let aov_mode = args.runtime_cfg.aov_debug_view as u32;
    if aov_mode > 0 {
        let p = profiler.begin_pass(d, cmd, "ultra_aov_inspector_1x");
        barrier_color(
            d,
            cmd,
            t.fx.ldr_c.image,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::GENERAL,
            vk::AccessFlags2::SHADER_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
        );
        let apc: [u32; 4] = [dw, dh, aov_mode, 0];
        t.ultra
            .aov_stage
            .dispatch(d, cmd, as_pod_bytes(&apc), dw, dh);
        profiler.end_pass(d, cmd, p);
    }
    let has_overlay =
        args.wire_vert_count > 0 || args.ui_idx_count > 0 || !args.styled_ui_quads.is_empty();
    if has_overlay {
        barrier_color(
            d,
            cmd,
            t.fx.ldr_c.image,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
        );
        if args.wire_vert_count > 0 {
            let p = profiler.begin_pass(d, cmd, "debug_wire_1x");
            record_debug_wire(
                d,
                cmd,
                wire_pipe,
                t.fx.ldr_c.view,
                dw,
                dh,
                wire_vbo,
                args.wire_vert_count,
                args.view_proj_cam_rel,
            );
            profiler.end_pass(d, cmd, p);
        }
        if !args.styled_ui_quads.is_empty() {
            let p = profiler.begin_pass(d, cmd, "ui_components_1x");
            ui_comp_pipe.record(d, cmd, t.fx.ldr_c.view, dw, dh, args.styled_ui_quads);
            profiler.end_pass(d, cmd, p);
        }
        if args.ui_idx_count > 0 {
            let p = profiler.begin_pass(d, cmd, "ui_hud_swash_1x");
            record_ui_overlay(
                d,
                cmd,
                sprite_pipe,
                t.fx.ldr_c.view,
                dw,
                dh,
                ui_vbo,
                ui_ibo,
                args.ui_idx_count,
            );
            profiler.end_pass(d, cmd, p);
        }
        barrier_color(
            d,
            cmd,
            t.fx.ldr_c.image,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            vk::AccessFlags2::TRANSFER_READ,
            vk::PipelineStageFlags2::TRANSFER,
        );
    } else {
        barrier_color(
            d,
            cmd,
            t.fx.ldr_c.image,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            vk::AccessFlags2::TRANSFER_READ,
            vk::PipelineStageFlags2::TRANSFER,
        );
    }

    let sub = vk::ImageSubresourceLayers {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    };
    let ext3 = vk::Extent3D {
        width: dw,
        height: dh,
        depth: 1,
    };
    match output {
        FullGfxOutput::OffscreenReadback { readback_buffer } => {
            let copy = [vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: sub,
                image_offset: vk::Offset3D::default(),
                image_extent: ext3,
            }];
            unsafe {
                d.cmd_copy_image_to_buffer(
                    cmd,
                    t.fx.ldr_c.image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    readback_buffer,
                    &copy,
                );
            }
        }
        FullGfxOutput::SwapchainPresent { image, format } => {
            let region = [vk::ImageBlit {
                src_subresource: sub,
                src_offsets: [
                    vk::Offset3D::default(),
                    vk::Offset3D {
                        x: dw as i32,
                        y: dh as i32,
                        z: 1,
                    },
                ],
                dst_subresource: sub,
                dst_offsets: [
                    vk::Offset3D::default(),
                    vk::Offset3D {
                        x: dw as i32,
                        y: dh as i32,
                        z: 1,
                    },
                ],
            }];
            if is_srgb_format(format) {
                barrier_color(
                    d,
                    cmd,
                    t.present_srgb.image,
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::AccessFlags2::TRANSFER_WRITE,
                    vk::PipelineStageFlags2::TRANSFER,
                );
                unsafe {
                    d.cmd_copy_image(
                        cmd,
                        t.fx.ldr_c.image,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        t.present_srgb.image,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &[vk::ImageCopy {
                            src_subresource: sub,
                            src_offset: vk::Offset3D::default(),
                            dst_subresource: sub,
                            dst_offset: vk::Offset3D::default(),
                            extent: ext3,
                        }],
                    );
                }
                barrier_color(
                    d,
                    cmd,
                    t.present_srgb.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    vk::AccessFlags2::TRANSFER_READ,
                    vk::PipelineStageFlags2::TRANSFER,
                );
                barrier_color(
                    d,
                    cmd,
                    image,
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::AccessFlags2::TRANSFER_WRITE,
                    vk::PipelineStageFlags2::TRANSFER,
                );
                unsafe {
                    d.cmd_blit_image(
                        cmd,
                        t.present_srgb.image,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        image,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &region,
                        vk::Filter::LINEAR,
                    );
                }
            } else {
                barrier_color(
                    d,
                    cmd,
                    image,
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::AccessFlags2::TRANSFER_WRITE,
                    vk::PipelineStageFlags2::TRANSFER,
                );
                unsafe {
                    d.cmd_blit_image(
                        cmd,
                        t.fx.ldr_c.image,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        image,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &region,
                        vk::Filter::LINEAR,
                    );
                }
            }
            barrier_color(
                d,
                cmd,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::PRESENT_SRC_KHR,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::BOTTOM_OF_PIPE,
            );
        }
    }
}
