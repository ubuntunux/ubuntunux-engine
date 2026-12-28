//! Command-buffer recording helpers (LUT bake + TAAU/RCAS/MotionBlur/DoF) for `PostFxChainPass` (`Phase 7-E`).

use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::postfx_pass::PostFxChainConfig;
use crate::rhi_vk::postfx_setup::PostFxGpuResources;
use crate::rhi_vk::postfx_tail::record_postfx_tail;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

#[allow(unsafe_code)]
pub(crate) fn record_bake_luts_once(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    fx: &PostFxGpuResources,
) {
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;
    let range = [vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }];
    for img in [fx.dummy_froxel.image, fx.hdr_history.image] {
        barrier_color(
            d,
            cmd,
            img,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::TRANSFER,
        );
        unsafe {
            d.cmd_clear_color_image(
                cmd,
                img,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &vk::ClearColorValue {
                    float32: [0.0, 0.0, 0.0, 1.0],
                },
                &range,
            );
        }
        barrier_color(
            d,
            cmd,
            img,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            rd,
            comp,
        );
    }

    barrier_color(
        d,
        cmd,
        fx.trans_lut.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let t_pc = [
        0.0058_f32, 0.0135, 0.0331, 8.0, 0.0040, 0.0040, 0.0040, 1.2, 1.0, 6360.0, 6420.0, 1.25,
    ];
    fx.trans_stage
        .dispatch(d, cmd, as_pod_bytes(&t_pc), 256, 64);
    barrier_color(
        d,
        cmd,
        fx.trans_lut.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    barrier_color(
        d,
        cmd,
        fx.irr_lut.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let i_pc = [
        0.0058_f32, 0.0135, 0.0331, 1.25, 0.0040, 0.0040, 0.0040, 0.25,
    ];
    fx.irr_stage.dispatch(d, cmd, as_pod_bytes(&i_pc), 64, 16);
    barrier_color(
        d,
        cmd,
        fx.irr_lut.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    barrier_color(
        d,
        cmd,
        fx.scat_lut.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let s_pc = [
        0.0058_f32, 0.0135, 0.0331, 8.0, 0.0040, 0.0040, 0.0040, 1.2, 1.0, 6360.0, 6420.0, 0.76,
    ];
    unsafe {
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, fx.scat_stage.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            fx.scat_stage.pipe_layout,
            0,
            &[fx.scat_stage.desc_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            fx.scat_stage.pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            as_pod_bytes(&s_pc),
        );
        d.cmd_dispatch(cmd, 8, 8, 8);
    }
    barrier_color(
        d,
        cmd,
        fx.scat_lut.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_postfx_chain(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    fx: &PostFxGpuResources,
    depth_img: vk::Image,
    alb_img: vk::Image,
    nrm_img: vk::Image,
    vel_img: vk::Image,
    int_w: u32,
    int_h: u32,
    disp_w: u32,
    disp_h: u32,
    jitter_ndc: [f32; 2],
    reset_history: bool,
    cfg: &PostFxChainConfig,
) {
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;

    cmd_image_barrier2_ex(
        d,
        cmd,
        depth_img,
        vk::ImageAspectFlags::DEPTH,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
        vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
        comp,
        rd,
    );
    for img in [alb_img, nrm_img, vel_img] {
        barrier_color(
            d,
            cmd,
            img,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            rd,
            comp,
        );
    }

    let p = profiler.begin_pass(d, cmd, "scene_hdr_internal");
    barrier_color(
        d,
        cmd,
        fx.hdr_internal.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    fx.sky_stage.dispatch(d, cmd, &[], int_w, int_h);
    barrier_color(
        d,
        cmd,
        fx.hdr_internal.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    record_postfx_from_hdr(
        d,
        cmd,
        profiler,
        fx,
        disp_w,
        disp_h,
        jitter_ndc,
        reset_history,
        cfg,
    );
}

/// Runs TAAU -> RCAS -> MotionBlur -> BokehDoF -> Bloom -> GodRays -> AutoExposure ->
/// AgX/ACES+LUT32 -> StylizedOutline -> Retro16Bit assuming `fx.hdr_internal`, `depth`,
/// `normal`, and `velocity` are already in `SHADER_READ_ONLY_OPTIMAL`.
#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_postfx_from_hdr(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    fx: &PostFxGpuResources,
    disp_w: u32,
    disp_h: u32,
    jitter_ndc: [f32; 2],
    reset_history: bool,
    cfg: &PostFxChainConfig,
) {
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;
    let disp_s = [
        disp_w as f32,
        disp_h as f32,
        1.0 / disp_w as f32,
        1.0 / disp_h as f32,
    ];

    let p = profiler.begin_pass(d, cmd, "taau_resolve");
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_a.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let taau_pc = [
        disp_s[0],
        disp_s[1],
        disp_s[2],
        disp_s[3],
        jitter_ndc[0],
        jitter_ndc[1],
        cfg.taau.history_weight,
        if reset_history || !cfg.taau.enabled {
            1.0
        } else {
            0.0
        },
    ];
    fx.taau_stage
        .dispatch(d, cmd, as_pod_bytes(&taau_pc), disp_w, disp_h);
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_a.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::AccessFlags2::TRANSFER_READ,
        vk::PipelineStageFlags2::TRANSFER,
    );
    barrier_color(
        d,
        cmd,
        fx.hdr_history.image,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::AccessFlags2::TRANSFER_WRITE,
        vk::PipelineStageFlags2::TRANSFER,
    );
    let sub = vk::ImageSubresourceLayers {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    };
    unsafe {
        d.cmd_copy_image(
            cmd,
            fx.hdr_disp_a.image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            fx.hdr_history.image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[vk::ImageCopy {
                src_subresource: sub,
                src_offset: vk::Offset3D::default(),
                dst_subresource: sub,
                dst_offset: vk::Offset3D::default(),
                extent: vk::Extent3D {
                    width: disp_w,
                    height: disp_h,
                    depth: 1,
                },
            }],
        );
    }
    barrier_color(
        d,
        cmd,
        fx.hdr_history.image,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_a.image,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "rcas_hdr");
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_b.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let rcas_pc = [
        disp_s[0],
        disp_s[1],
        cfg.taau.rcas_sharpness,
        if cfg.rcas_enabled { 1.0 } else { 0.0 },
    ];
    fx.rcas_stage
        .dispatch(d, cmd, as_pod_bytes(&rcas_pc), disp_w, disp_h);
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_b.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "motion_blur");
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_a.image,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let mb_pc = [
        disp_s[0],
        disp_s[1],
        disp_s[2],
        disp_s[3],
        cfg.motion_blur.strength,
        cfg.motion_blur.max_radius_uv,
        if cfg.motion_blur.enabled { 1.0 } else { 0.0 },
        0.0,
    ];
    fx.mblur_stage
        .dispatch(d, cmd, as_pod_bytes(&mb_pc), disp_w, disp_h);
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_a.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "bokeh_dof");
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_b.image,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let dof_pc = [
        disp_s[0],
        disp_s[1],
        disp_s[2],
        disp_s[3],
        cfg.dof.focus_depth_rev_z,
        cfg.dof.coc_scale,
        cfg.dof.max_radius_px,
        if cfg.dof.enabled { 1.0 } else { 0.0 },
    ];
    fx.dof_stage
        .dispatch(d, cmd, as_pod_bytes(&dof_pc), disp_w, disp_h);
    barrier_color(
        d,
        cmd,
        fx.hdr_disp_b.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    record_postfx_tail(d, cmd, profiler, fx, disp_w, disp_h, cfg);
}
