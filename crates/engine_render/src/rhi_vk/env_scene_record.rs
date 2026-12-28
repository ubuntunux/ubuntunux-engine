//! Command-buffer recording helpers for `EnvironmentScenePass` (`Phase 7-D`).

use crate::passes::{AtmosphereParams, FroxelFogConfig, OceanWaterConfig};
use crate::rhi_vk::arena::GeometryArena;
use crate::rhi_vk::bindless::{GBufferPushConstants, as_pod_bytes};
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::env_scene_pass::TranslucentDrawRef;
use crate::rhi_vk::env_scene_setup::EnvGpuResources;
use crate::rhi_vk::gbuffer_targets::GBufferTargets;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_compute_env(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    targets: &GBufferTargets,
    e: &EnvGpuResources,
    atmo: &AtmosphereParams,
    fog: &FroxelFogConfig,
    ocean: &OceanWaterConfig,
    time_sec: f32,
) {
    let (w, h) = (targets.width, targets.height);
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;

    let p = profiler.begin_pass(d, cmd, "bruneton_atmo_luts");
    barrier_color(
        d,
        cmd,
        e.transmittance_lut.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let t_pc = [
        atmo.rayleigh_scale[0],
        atmo.rayleigh_scale[1],
        atmo.rayleigh_scale[2],
        atmo.rayleigh_height_km,
        atmo.mie_scale[0],
        atmo.mie_scale[1],
        atmo.mie_scale[2],
        atmo.mie_height_km,
        atmo.ozone_scale,
        atmo.planet_radius_km,
        atmo.atmosphere_radius_km,
        atmo.sun_intensity,
    ];
    e.trans_stage.dispatch(d, cmd, as_pod_bytes(&t_pc), 256, 64);
    barrier_color(
        d,
        cmd,
        e.transmittance_lut.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    barrier_color(
        d,
        cmd,
        e.irradiance_lut.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let i_pc = [
        atmo.rayleigh_scale[0],
        atmo.rayleigh_scale[1],
        atmo.rayleigh_scale[2],
        atmo.sun_intensity,
        atmo.mie_scale[0],
        atmo.mie_scale[1],
        atmo.mie_scale[2],
        atmo.ground_albedo,
    ];
    e.irr_stage.dispatch(d, cmd, as_pod_bytes(&i_pc), 64, 16);
    barrier_color(
        d,
        cmd,
        e.irradiance_lut.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    barrier_color(
        d,
        cmd,
        e.scattering_lut.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let s_pc = [
        atmo.rayleigh_scale[0],
        atmo.rayleigh_scale[1],
        atmo.rayleigh_scale[2],
        atmo.rayleigh_height_km,
        atmo.mie_scale[0],
        atmo.mie_scale[1],
        atmo.mie_scale[2],
        atmo.mie_height_km,
        atmo.ozone_scale,
        atmo.planet_radius_km,
        atmo.atmosphere_radius_km,
        atmo.mie_g,
    ];
    unsafe {
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, e.scat_stage.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            e.scat_stage.pipe_layout,
            0,
            &[e.scat_stage.desc_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            e.scat_stage.pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            as_pod_bytes(&s_pc),
        );
        d.cmd_dispatch(cmd, 8, 8, 8);
    }
    barrier_color(
        d,
        cmd,
        e.scattering_lut.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "froxel_fog_3d");
    barrier_color(
        d,
        cmd,
        e.froxel_raw.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let inj_pc: [u32; 16] = [
        atmo.sun_dir[0].to_bits(),
        atmo.sun_dir[1].to_bits(),
        atmo.sun_dir[2].to_bits(),
        fog.density.to_bits(),
        fog.sun_color[0].to_bits(),
        fog.sun_color[1].to_bits(),
        fog.sun_color[2].to_bits(),
        fog.anisotropy_g.to_bits(),
        atmo.moon_dir[0].to_bits(),
        atmo.moon_dir[1].to_bits(),
        atmo.moon_dir[2].to_bits(),
        0.9_f32.to_bits(),
        1,
        time_sec.to_bits(),
        fog.height_falloff.to_bits(),
        fog.far_m.to_bits(),
    ];
    unsafe {
        d.cmd_bind_pipeline(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            e.frox_inj_stage.pipeline,
        );
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            e.frox_inj_stage.pipe_layout,
            0,
            &[e.frox_inj_stage.desc_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            e.frox_inj_stage.pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            as_pod_bytes(&inj_pc),
        );
        d.cmd_dispatch(cmd, 80u32.div_ceil(4), 45u32.div_ceil(4), 32u32.div_ceil(4));
    }
    barrier_color(
        d,
        cmd,
        e.froxel_raw.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    barrier_color(
        d,
        cmd,
        e.froxel_integrated.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let int_pc = [fog.far_m, fog.extinction_scale, 0.0, 0.0];
    e.frox_int_stage
        .dispatch(d, cmd, as_pod_bytes(&int_pc), 80, 45);
    barrier_color(
        d,
        cmd,
        e.froxel_integrated.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "fft_ocean_spectrum");
    barrier_color(
        d,
        cmd,
        e.ocean_disp.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let o_pc: [u32; 8] = [
        128,
        time_sec.to_bits(),
        ocean.wind_speed.to_bits(),
        ocean.rain_intensity.to_bits(),
        ocean.wind_dir[0].to_bits(),
        ocean.wind_dir[1].to_bits(),
        ocean.patch_size_m.to_bits(),
        ocean.choppiness.to_bits(),
    ];
    unsafe {
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, e.ocean_stage.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            e.ocean_stage.pipe_layout,
            0,
            &[e.ocean_stage.desc_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            e.ocean_stage.pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            as_pod_bytes(&o_pc),
        );
        d.cmd_dispatch(cmd, 8, 8, 1);
    }
    barrier_color(
        d,
        cmd,
        e.ocean_disp.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        vk::PipelineStageFlags2::ALL_GRAPHICS,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "atmo_sky_composite");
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
        vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
        vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
        comp,
        rd,
    );
    barrier_color(
        d,
        cmd,
        targets.rt0_albedo.image,
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    barrier_color(
        d,
        cmd,
        targets.rt2_normal.image,
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    barrier_color(
        d,
        cmd,
        e.hdr_main.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    e.sky_comp_stage.dispatch(d, cmd, &[], w, h);
    profiler.end_pass(d, cmd, p);
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_translucent_pass(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    targets: &GBufferTargets,
    e: &EnvGpuResources,
    bindless_set: vk::DescriptorSet,
    arena: &GeometryArena,
    water: &[TranslucentDrawRef],
    fx: &[TranslucentDrawRef],
) {
    let (w, h) = (targets.width, targets.height);
    barrier_color(
        d,
        cmd,
        e.hdr_main.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::AccessFlags2::TRANSFER_READ,
        vk::PipelineStageFlags2::TRANSFER,
    );
    barrier_color(
        d,
        cmd,
        e.hdr_opaque_copy.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::AccessFlags2::TRANSFER_WRITE,
        vk::PipelineStageFlags2::TRANSFER,
    );
    let extent = vk::Extent3D {
        width: w,
        height: h,
        depth: 1,
    };
    let sub = vk::ImageSubresourceLayers {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    };
    unsafe {
        d.cmd_copy_image(
            cmd,
            e.hdr_main.image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            e.hdr_opaque_copy.image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[vk::ImageCopy {
                src_subresource: sub,
                src_offset: vk::Offset3D::default(),
                dst_subresource: sub,
                dst_offset: vk::Offset3D::default(),
                extent,
            }],
        );
    }
    barrier_color(
        d,
        cmd,
        e.hdr_opaque_copy.image,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::AccessFlags2::SHADER_READ,
        vk::PipelineStageFlags2::FRAGMENT_SHADER,
    );
    barrier_color(
        d,
        cmd,
        e.hdr_main.image,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
        vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
    );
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
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL,
        vk::PipelineStageFlags2::COMPUTE_SHADER,
        vk::AccessFlags2::SHADER_READ,
        vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS | vk::PipelineStageFlags2::FRAGMENT_SHADER,
        vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ | vk::AccessFlags2::SHADER_READ,
    );
    let p = profiler.begin_pass(d, cmd, "forward_water_and_fx");
    let c_att = [vk::RenderingAttachmentInfo::default()
        .image_view(e.hdr_main.view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::LOAD)
        .store_op(vk::AttachmentStoreOp::STORE)];
    let d_att = vk::RenderingAttachmentInfo::default()
        .image_view(targets.depth.view)
        .image_layout(vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::LOAD)
        .store_op(vk::AttachmentStoreOp::STORE);
    let ext2 = vk::Extent2D {
        width: w,
        height: h,
    };
    let r_info = vk::RenderingInfo::default()
        .render_area(vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: ext2,
        })
        .layer_count(1)
        .color_attachments(&c_att)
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
        width: w as f32,
        height: h as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    }];
    let sc = [vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent: ext2,
    }];
    unsafe {
        d.cmd_begin_rendering(cmd, &r_info);
        d.cmd_set_viewport(cmd, 0, &vp);
        d.cmd_set_scissor(cmd, 0, &sc);
        d.cmd_bind_vertex_buffers(cmd, 0, &[arena.vertex_buffer.buffer], &[0]);
        d.cmd_bind_index_buffer(cmd, arena.index_buffer.buffer, 0, vk::IndexType::UINT32);
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, e.water_pipe.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::GRAPHICS,
            e.water_pipe.pipe_layout,
            0,
            &[bindless_set, e.water_set1],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            e.water_pipe.pipe_layout,
            vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
            0,
            as_pod_bytes(std::slice::from_ref(&pc)),
        );
        for dr in water {
            d.cmd_draw_indexed(
                cmd,
                dr.slice.index_count,
                1,
                dr.slice.first_index,
                dr.slice.vertex_offset,
                dr.instance_index,
            );
        }
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, e.fx_pipe.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::GRAPHICS,
            e.fx_pipe.pipe_layout,
            0,
            &[bindless_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            e.fx_pipe.pipe_layout,
            vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
            0,
            as_pod_bytes(std::slice::from_ref(&pc)),
        );
        for dr in fx {
            d.cmd_draw_indexed(
                cmd,
                dr.slice.index_count,
                1,
                dr.slice.first_index,
                dr.slice.vertex_offset,
                dr.instance_index,
            );
        }
        d.cmd_end_rendering(cmd);
    }
    profiler.end_pass(d, cmd, p);
}
