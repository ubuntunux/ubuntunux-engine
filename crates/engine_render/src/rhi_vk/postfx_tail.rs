//! Bloom, God-Rays, Auto-Exposure, Tonemap/LUT32, Outline & 16-Bit Retro recording (`Phase 7-E`).

use crate::passes::TonemapOperator;
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::postfx_pass::PostFxChainConfig;
use crate::rhi_vk::postfx_setup::PostFxGpuResources;
use crate::rhi_vk::profiler::VkGpuProfiler;
use ash::vk;

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_postfx_tail(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    fx: &PostFxGpuResources,
    disp_w: u32,
    disp_h: u32,
    cfg: &PostFxChainConfig,
) {
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;
    let rw = wr | rd;
    let disp_s = [
        disp_w as f32,
        disp_h as f32,
        1.0 / disp_w as f32,
        1.0 / disp_h as f32,
    ];
    let (w0, h0) = (disp_w / 2, disp_h / 2);
    let (w1, h1) = (disp_w / 4, disp_h / 4);
    let (w2, h2) = (disp_w / 8, disp_h / 8);

    // 6. Karis + CoD Dual-Filter 3-mip Bloom
    let p = profiler.begin_pass(d, cmd, "bloom_dual_filter");
    let bloom_pc = |w: u32, h: u32, thresh: f32, inten: f32, mode: u32| -> [u32; 8] {
        [
            (w as f32).to_bits(),
            (h as f32).to_bits(),
            (1.0 / w as f32).to_bits(),
            (1.0 / h as f32).to_bits(),
            thresh.to_bits(),
            inten.to_bits(),
            mode,
            0,
        ]
    };
    barrier_color(
        d,
        cmd,
        fx.bloom_m0.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let b_int = if cfg.bloom_rays.bloom_enabled {
        cfg.bloom_rays.bloom_intensity
    } else {
        0.0
    };
    fx.bloom_pre_stage.dispatch(
        d,
        cmd,
        as_pod_bytes(&bloom_pc(w0, h0, cfg.bloom_rays.bloom_threshold, b_int, 0)),
        w0,
        h0,
    );
    barrier_color(
        d,
        cmd,
        fx.bloom_m0.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    barrier_color(
        d,
        cmd,
        fx.bloom_m1.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    fx.bloom_down1_stage
        .dispatch(d, cmd, as_pod_bytes(&bloom_pc(w1, h1, 0.0, 1.0, 1)), w1, h1);
    barrier_color(
        d,
        cmd,
        fx.bloom_m1.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    barrier_color(
        d,
        cmd,
        fx.bloom_m2.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    fx.bloom_down2_stage
        .dispatch(d, cmd, as_pod_bytes(&bloom_pc(w2, h2, 0.0, 1.0, 1)), w2, h2);
    barrier_color(
        d,
        cmd,
        fx.bloom_m2.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    barrier_color(
        d,
        cmd,
        fx.bloom_m1.image,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::GENERAL,
        rw,
        comp,
    );
    fx.bloom_up1_stage.dispatch(
        d,
        cmd,
        as_pod_bytes(&bloom_pc(w1, h1, 0.0, 0.85, 2)),
        w1,
        h1,
    );
    barrier_color(
        d,
        cmd,
        fx.bloom_m1.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    barrier_color(
        d,
        cmd,
        fx.bloom_m0.image,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::GENERAL,
        rw,
        comp,
    );
    fx.bloom_up0_stage.dispatch(
        d,
        cmd,
        as_pod_bytes(&bloom_pc(w0, h0, 0.0, 0.85, 2)),
        w0,
        h0,
    );
    barrier_color(
        d,
        cmd,
        fx.bloom_m0.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    // 7. Radial God-Rays
    let p = profiler.begin_pass(d, cmd, "god_rays");
    barrier_color(
        d,
        cmd,
        fx.god_rays_img.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let r_pc = [
        w0 as f32,
        h0 as f32,
        cfg.bloom_rays.sun_uv[0],
        cfg.bloom_rays.sun_uv[1],
        cfg.bloom_rays.god_rays_density,
        cfg.bloom_rays.god_rays_decay,
        cfg.bloom_rays.god_rays_intensity,
        if cfg.bloom_rays.god_rays_enabled {
            1.0
        } else {
            0.0
        },
    ];
    fx.rays_stage.dispatch(d, cmd, as_pod_bytes(&r_pc), w0, h0);
    barrier_color(
        d,
        cmd,
        fx.god_rays_img.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    // 8. Auto-Exposure
    let p = profiler.begin_pass(d, cmd, "auto_exposure");
    let e_pc = [
        disp_s[0],
        disp_s[1],
        crate::rhi_vk::stoneage_ultra_constants::AUTO_EXPOSURE_TARGET_KEY_DAY,
        0.55,
        1.45,
        0.35,
        if cfg.tonemap.use_auto_exposure {
            1.0
        } else {
            0.0
        },
        0.0,
    ];
    unsafe {
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, fx.exp_stage.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            fx.exp_stage.pipe_layout,
            0,
            &[fx.exp_stage.desc_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            fx.exp_stage.pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            as_pod_bytes(&e_pc),
        );
        d.cmd_dispatch(cmd, 1, 1, 1);
    }
    let buf_b = [vk::BufferMemoryBarrier2::default()
        .src_stage_mask(comp)
        .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
        .dst_stage_mask(comp)
        .dst_access_mask(vk::AccessFlags2::SHADER_READ)
        .buffer(fx.exposure_ssbo.buffer)
        .offset(0)
        .size(vk::WHOLE_SIZE)];
    unsafe {
        d.cmd_pipeline_barrier2(
            cmd,
            &vk::DependencyInfo::default().buffer_memory_barriers(&buf_b),
        )
    };
    profiler.end_pass(d, cmd, p);

    // 9. Tonemap + 32^3 LUT -> ldr_a
    let p = profiler.begin_pass(d, cmd, "tonemap_grade_lut32");
    barrier_color(
        d,
        cmd,
        fx.ldr_a.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let op_u = match cfg.tonemap.operator {
        TonemapOperator::AgxPunchy => 0u32,
        TonemapOperator::AcesFilmic => 1u32,
    };
    let t_pc: [u32; 12] = [
        disp_s[0].to_bits(),
        disp_s[1].to_bits(),
        disp_s[2].to_bits(),
        disp_s[3].to_bits(),
        cfg.tonemap.manual_exposure.to_bits(),
        if cfg.bloom_rays.bloom_enabled {
            1.0_f32
        } else {
            0.0
        }
        .to_bits(),
        if cfg.bloom_rays.god_rays_enabled {
            1.0_f32
        } else {
            0.0
        }
        .to_bits(),
        cfg.tonemap.lut_strength.to_bits(),
        cfg.tonemap.vignette_strength.to_bits(),
        op_u,
        u32::from(cfg.tonemap.use_auto_exposure),
        0,
    ];
    let tone_st = if cfg.tonemap.lut_strength > 0.001 {
        &fx.tone_warm_stage
    } else {
        &fx.tone_neutral_stage
    };
    tone_st.dispatch(d, cmd, as_pod_bytes(&t_pc), disp_w, disp_h);
    barrier_color(
        d,
        cmd,
        fx.ldr_a.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    // 10. Stylized Ink Outline -> ldr_b
    let p = profiler.begin_pass(d, cmd, "stylized_outline");
    barrier_color(
        d,
        cmd,
        fx.ldr_b.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let o_pc = [
        disp_s[0],
        disp_s[1],
        disp_s[2],
        disp_s[3],
        cfg.outline.depth_threshold,
        cfg.outline.normal_threshold,
        cfg.outline.ink_strength,
        if cfg.outline.enabled { 1.0 } else { 0.0 },
    ];
    fx.outline_stage
        .dispatch(d, cmd, as_pod_bytes(&o_pc), disp_w, disp_h);
    barrier_color(
        d,
        cmd,
        fx.ldr_b.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    // 11. 16-Bit Retro -> ldr_c
    let p = profiler.begin_pass(d, cmd, "retro_16bit");
    barrier_color(
        d,
        cmd,
        fx.ldr_c.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let ret_pc = [
        disp_s[0],
        disp_s[1],
        cfg.retro.pixel_scale,
        cfg.retro.dither_strength,
        if cfg.retro.enabled { 1.0 } else { 0.0 },
        0.0,
        0.0,
        0.0,
    ];
    fx.retro_stage
        .dispatch(d, cmd, as_pod_bytes(&ret_pc), disp_w, disp_h);
    profiler.end_pass(d, cmd, p);
}
