//! Atmosphere/Cloud LUT one-time baking and Froxel Volumetric Fog + Cloud Composite recording.

use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::full_gfx_history::{
    record_build_scene_color_mips, record_copy_image_2d, record_init_temporal_histories,
};
use crate::rhi_vk::full_gfx_record::FullGfxRecordArgs;
use crate::rhi_vk::full_gfx_setup::FullGraphicsTargets;
use crate::rhi_vk::full_gfx_ultra_setup::{FROXEL_D, FROXEL_H, FROXEL_W};
use crate::rhi_vk::ibl_probe_ultra::UltraIblProbe;
use crate::rhi_vk::postfx_record::record_bake_luts_once;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

#[allow(unsafe_code)]
pub(crate) fn record_bake_ultra_luts_once(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    t: &mut FullGraphicsTargets,
    ibl: &mut UltraIblProbe,
) {
    if t.luts_baked {
        return;
    }
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;

    // Always initialize procedural LUTs so `ibl` and `multiscatter_stage` see SHADER_READ_ONLY_OPTIMAL;
    // `atmo_comp_stage` bindings 1/2/3/10/11/12 still sample the uploaded StoneAge DDS textures.
    record_bake_luts_once(d, cmd, &t.fx);
    ibl.record_bake_brdf_once(d, cmd);
    barrier_color(
        d,
        cmd,
        t.ultra.multiscatter_lut.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    t.ultra.multiscatter_stage.dispatch(d, cmd, &[], 32, 32);
    barrier_color(
        d,
        cmd,
        t.ultra.multiscatter_lut.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    if !t.ultra.cloud_noise_from_dds {
        cmd_image_barrier2_ex(
            d,
            cmd,
            t.ultra.cloud_noise_3d.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            comp,
            vk::AccessFlags2::NONE,
            comp,
            wr,
        );
        unsafe {
            d.cmd_bind_pipeline(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                t.ultra.cloud_noise_stage.pipeline,
            );
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                t.ultra.cloud_noise_stage.pipe_layout,
                0,
                &[t.ultra.cloud_noise_stage.desc_set],
                &[],
            );
            d.cmd_dispatch(cmd, 8, 8, 8);
        }
        cmd_image_barrier2_ex(
            d,
            cmd,
            t.ultra.cloud_noise_3d.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            comp,
            wr,
            comp,
            rd,
        );
    }

    record_init_temporal_histories(d, cmd, t);
    t.luts_baked = true;
}

#[allow(unsafe_code)]
pub(crate) fn record_froxel_and_atmo(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    t: &FullGraphicsTargets,
    args: &FullGfxRecordArgs<'_>,
) {
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;
    let (iw, ih) = (t.int_w, t.int_h);
    let rcfg = args.runtime_cfg;

    let p = profiler.begin_pass(d, cmd, "froxel_fog_160_ultra");
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.ultra.froxel_raw.image,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        comp,
        vk::AccessFlags2::NONE,
        comp,
        wr,
    );
    let fog_density = if rcfg.enable_volumetric_fog {
        0.0022 + rcfg.rain_intensity * 0.0055
    } else if rcfg.enable_height_fog {
        0.0010
    } else {
        0.0
    };
    let inj_pc: [u32; 16] = [
        args.sun_dir[0].to_bits(),
        args.sun_dir[1].to_bits(),
        args.sun_dir[2].to_bits(),
        fog_density.to_bits(),
        1.0_f32.to_bits(),
        0.86_f32.to_bits(),
        0.66_f32.to_bits(),
        0.62_f32.to_bits(),
        args.moon_dir[0].to_bits(),
        args.moon_dir[1].to_bits(),
        args.moon_dir[2].to_bits(),
        if args.frame_index == 0 {
            0.0_f32
        } else {
            0.72_f32
        }
        .to_bits(),
        0,
        args.time_sec.to_bits(),
        1.0_f32.to_bits(),
        crate::rhi_vk::stoneage_ultra_constants::FROXEL_FAR_M.to_bits(),
    ];
    unsafe {
        d.cmd_bind_pipeline(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            t.ultra.frox_inj_stage.pipeline,
        );
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            t.ultra.frox_inj_stage.pipe_layout,
            0,
            &[t.ultra.frox_inj_stage.desc_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            t.ultra.frox_inj_stage.pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            as_pod_bytes(&inj_pc),
        );
        d.cmd_dispatch(
            cmd,
            FROXEL_W.div_ceil(4),
            FROXEL_H.div_ceil(4),
            FROXEL_D.div_ceil(4),
        );
    }
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.ultra.froxel_raw.image,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        comp,
        wr,
        comp,
        rd,
    );
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.ultra.froxel_integrated.image,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        comp,
        vk::AccessFlags2::NONE,
        comp,
        wr,
    );
    let int_pc = [
        crate::rhi_vk::stoneage_ultra_constants::FROXEL_FAR_M,
        0.45,
        crate::rhi_vk::stoneage_ultra_constants::FROXEL_NEAR_M,
        0.0,
    ];
    t.ultra
        .frox_int_stage
        .dispatch(d, cmd, as_pod_bytes(&int_pc), FROXEL_W, FROXEL_H);
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.ultra.froxel_integrated.image,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        comp,
        wr,
        comp,
        rd,
    );
    record_copy_image_2d(
        d,
        cmd,
        t.ultra.froxel_raw.image,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        t.ultra.froxel_history.image,
        FROXEL_W,
        FROXEL_H,
        FROXEL_D,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "atmo_clouds_composite");
    barrier_color(
        d,
        cmd,
        t.fx.hdr_internal.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    t.ultra.atmo_comp_stage.dispatch(
        d,
        cmd,
        as_pod_bytes(std::slice::from_ref(&args.env_celestial)),
        iw,
        ih,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "prev_scene_hdr_mips");
    record_build_scene_color_mips(d, cmd, t);
    profiler.end_pass(d, cmd, p);
}
