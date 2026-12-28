//! Single-command-buffer recording for the unified real-time full-graphics pipeline:
//! Hi-Z Indirect 4-MRT G-Buffer -> Decals -> IBL -> GTAO/SSR/SSGI -> Linear-HDR Deferred ->
//! 3D Froxel Fog -> Bruneton Sky Composite -> Particles/FX -> PostFX -> 1.0x Overlay -> Present.

use crate::passes::ScreenSpaceGiConfig;
use crate::rhi_vk::arena::GeometryArena;
use crate::rhi_vk::bindless::{GBufferPushConstants, GlobalBindlessTable, as_pod_bytes};
use crate::rhi_vk::deferred_setup::{barrier_color, record_gbuffer_pass};
use crate::rhi_vk::full_gfx_present::{record_overlay_and_present, record_particles_and_fx_hdr};
use crate::rhi_vk::full_gfx_setup::FullGraphicsTargets;
use crate::rhi_vk::full_gfx_types::FullGfxOutput;
use crate::rhi_vk::ibl_probe::DynamicCubemapIbl;
use crate::rhi_vk::overlay_setup::{DebugWireGpuPipe, Sprite2dGpuPipe};
use crate::rhi_vk::particles_setup::{FxTranslucentPipe, ParticleComputePipe};
use crate::rhi_vk::postfx_pass::PostFxChainConfig;
use crate::rhi_vk::postfx_record::{record_bake_luts_once, record_postfx_from_hdr};
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

pub(crate) struct FullGfxRecordArgs<'a> {
    pub inst_count: u32,
    pub decal_count: u32,
    pub frustum_planes: [[f32; 4]; 6],
    pub near_plane: f32,
    pub frame_index: u32,
    pub sky_blend_ratio: f32,
    pub sun_dir: [f32; 3],
    pub moon_dir: [f32; 3],
    pub time_sec: f32,
    pub cam_right: [f32; 3],
    pub cam_up: [f32; 3],
    pub view_proj_cam_rel: [[f32; 4]; 4],
    pub particle_count: u32,
    pub ribbon_vert_count: u32,
    pub ui_idx_count: u32,
    pub wire_vert_count: u32,
    pub jitter_ndc: [f32; 2],
    pub gi_cfg: &'a ScreenSpaceGiConfig,
    pub postfx_cfg: &'a PostFxChainConfig,
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_full_gfx_frame(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    t: &mut FullGraphicsTargets,
    bindless: &GlobalBindlessTable,
    arena: &GeometryArena,
    gbuf_pipe: &crate::rhi_vk::gbuffer_targets::GBufferPipeline,
    ibl: &DynamicCubemapIbl,
    particle_pipe: &ParticleComputePipe,
    fx_pipe_hdr: &FxTranslucentPipe,
    particle_vbo: vk::Buffer,
    ribbon_vbo: vk::Buffer,
    sprite_pipe: &Sprite2dGpuPipe,
    wire_pipe: &DebugWireGpuPipe,
    ui_vbo: vk::Buffer,
    ui_ibo: vk::Buffer,
    wire_vbo: vk::Buffer,
    args: &FullGfxRecordArgs<'_>,
    output: FullGfxOutput,
) {
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let wr = vk::AccessFlags2::SHADER_WRITE;
    let rd = vk::AccessFlags2::SHADER_READ;
    let rw = rd | wr;
    let (iw, ih) = (t.int_w, t.int_h);
    let (dw, dh) = (t.disp_w, t.disp_h);
    let screen = [iw as f32, ih as f32, 1.0 / iw as f32, 1.0 / ih as f32];

    if !t.luts_baked {
        record_bake_luts_once(d, cmd, &t.fx);
        barrier_color(
            d,
            cmd,
            t.culler.hiz_pyramid.image,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            rd,
            comp,
        );
        t.luts_baked = true;
    }

    // 1. Hi-Z Frustum Cull + 4-MRT Bindless G-Buffer (0.67x)
    let p = profiler.begin_pass(d, cmd, "hiz_cull");
    t.culler.record_cull_instances(
        d,
        cmd,
        bindless.instance_ssbo.buffer,
        args.inst_count,
        args.frustum_planes,
        args.near_plane,
        false,
    );
    profiler.end_pass(d, cmd, p);

    let gb_pc = GBufferPushConstants {
        archetype_flags: 0,
        frame_index: args.frame_index,
        dither_override: 0.0,
        pad: 0.0,
    };
    let p = profiler.begin_pass(d, cmd, "gbuffer_4mrt_indirect");
    record_gbuffer_pass(
        d,
        cmd,
        &t.gbuffer,
        gbuf_pipe,
        bindless.descriptor_set,
        arena,
        &t.culler,
        args.inst_count,
        &gb_pc,
    );
    profiler.end_pass(d, cmd, p);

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
        vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
        vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
        comp,
        rd,
    );
    let p = profiler.begin_pass(d, cmd, "generate_min_z");
    t.culler
        .record_build_hiz(d, cmd, t.gbuffer.depth.view, iw, ih);
    profiler.end_pass(d, cmd, p);

    for img in [t.gbuffer.rt2_normal.image, t.gbuffer.rt3_velocity.image] {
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
    for img in [t.gbuffer.rt0_albedo.image, t.gbuffer.rt1_material.image] {
        barrier_color(
            d,
            cmd,
            img,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::GENERAL,
            rw,
            comp,
        );
    }

    // 2. Deferred Decals
    if args.decal_count > 0 {
        let p = profiler.begin_pass(d, cmd, "deferred_decals");
        let pc = [
            screen[0].to_bits(),
            screen[1].to_bits(),
            screen[2].to_bits(),
            screen[3].to_bits(),
            args.decal_count,
            0,
            0,
            0,
        ];
        t.deferred
            .decal_stage
            .dispatch(d, cmd, as_pod_bytes(&pc), iw, ih);
        profiler.end_pass(d, cmd, p);
    }
    for img in [t.gbuffer.rt0_albedo.image, t.gbuffer.rt1_material.image] {
        barrier_color(
            d,
            cmd,
            img,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            rd,
            comp,
        );
    }

    // 3. Dynamic Cubemap IBL + GTAO/Bent-Normal + SSR + 1-Bounce SSGI + Linear-HDR Deferred
    let p = profiler.begin_pass(d, cmd, "dynamic_ibl");
    ibl.record_update_ibl(d, cmd, args.sky_blend_ratio, 0.35);
    profiler.end_pass(d, cmd, p);

    for img in [
        t.deferred.gtao_img.image,
        t.deferred.ssr_img.image,
        t.deferred.ssgi_img.image,
        t.deferred.lit_img.image,
    ] {
        barrier_color(
            d,
            cmd,
            img,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            wr,
            comp,
        );
    }
    let gi = args.gi_cfg;
    let p = profiler.begin_pass(d, cmd, "gtao_bent_normal");
    let gpc = [
        screen[0],
        screen[1],
        screen[2],
        screen[3],
        gi.gtao_radius_m,
        gi.gtao_power,
        gi.gtao_bias,
        args.frame_index as f32,
    ];
    t.deferred
        .gtao_stage
        .dispatch(d, cmd, as_pod_bytes(&gpc), iw, ih);
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "ssr_trace");
    let spc = [
        screen[0],
        screen[1],
        screen[2],
        screen[3],
        gi.ssr_max_distance_m,
        gi.ssr_thickness_m,
        gi.ssr_roughness_cutoff,
        gi.ssr_intensity,
    ];
    t.deferred
        .ssr_stage
        .dispatch(d, cmd, as_pod_bytes(&spc), iw, ih);
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "ssgi_trace");
    let ipc = [
        screen[0],
        screen[1],
        screen[2],
        screen[3],
        gi.ssgi_radius_m,
        gi.ssgi_intensity,
        gi.ssgi_thickness_m,
        args.frame_index as f32,
    ];
    t.deferred
        .ssgi_stage
        .dispatch(d, cmd, as_pod_bytes(&ipc), iw, ih);
    profiler.end_pass(d, cmd, p);

    for img in [
        t.deferred.gtao_img.image,
        t.deferred.ssr_img.image,
        t.deferred.ssgi_img.image,
    ] {
        barrier_color(
            d,
            cmd,
            img,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            rd,
            comp,
        );
    }

    let p = profiler.begin_pass(d, cmd, "deferred_lighting_hdr");
    t.deferred.lit_stage.dispatch(d, cmd, &[], iw, ih);
    profiler.end_pass(d, cmd, p);
    barrier_color(
        d,
        cmd,
        t.deferred.lit_img.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    // 4. Subtle 3D Froxel Volumetric Fog (80x45x32) + Bruneton Sky/Aerial Perspective -> hdr_internal
    let p = profiler.begin_pass(d, cmd, "froxel_fog_3d");
    barrier_color(
        d,
        cmd,
        t.froxel_raw.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let inj_pc: [u32; 16] = [
        args.sun_dir[0].to_bits(),
        args.sun_dir[1].to_bits(),
        args.sun_dir[2].to_bits(),
        0.0028_f32.to_bits(),
        1.0_f32.to_bits(),
        0.82_f32.to_bits(),
        0.60_f32.to_bits(),
        0.58_f32.to_bits(),
        args.moon_dir[0].to_bits(),
        args.moon_dir[1].to_bits(),
        args.moon_dir[2].to_bits(),
        0.35_f32.to_bits(),
        1,
        args.time_sec.to_bits(),
        1.8_f32.to_bits(),
        90.0_f32.to_bits(),
    ];
    unsafe {
        d.cmd_bind_pipeline(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            t.frox_inj_stage.pipeline,
        );
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            t.frox_inj_stage.pipe_layout,
            0,
            &[t.frox_inj_stage.desc_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            t.frox_inj_stage.pipe_layout,
            vk::ShaderStageFlags::COMPUTE,
            0,
            as_pod_bytes(&inj_pc),
        );
        d.cmd_dispatch(cmd, 80u32.div_ceil(4), 45u32.div_ceil(4), 32u32.div_ceil(4));
    }
    barrier_color(
        d,
        cmd,
        t.froxel_raw.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    barrier_color(
        d,
        cmd,
        t.froxel_integrated.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    let int_pc = [90.0_f32, 0.35, 0.0, 0.0];
    t.frox_int_stage
        .dispatch(d, cmd, as_pod_bytes(&int_pc), 80, 45);
    barrier_color(
        d,
        cmd,
        t.froxel_integrated.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "atmo_deferred_composite");
    barrier_color(
        d,
        cmd,
        t.fx.hdr_internal.image,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::GENERAL,
        wr,
        comp,
    );
    t.atmo_comp_stage.dispatch(d, cmd, &[], iw, ih);
    profiler.end_pass(d, cmd, p);

    // 5. GPU Compute Particles + HDR Forward Translucent Ribbon Trail
    record_particles_and_fx_hdr(
        d,
        cmd,
        profiler,
        t,
        particle_pipe,
        fx_pipe_hdr,
        particle_vbo,
        ribbon_vbo,
        args,
    );

    // 6. Full Phase 7-E Post-FX Chain (0.67x -> 1.0x)
    record_postfx_from_hdr(
        d,
        cmd,
        profiler,
        &t.fx,
        dw,
        dh,
        args.jitter_ndc,
        !t.history_valid,
        args.postfx_cfg,
    );
    t.history_valid = true;

    // 7. Native 1.0x Overlay + Zero-Double-Gamma Present/Readback
    record_overlay_and_present(
        d,
        cmd,
        profiler,
        t,
        sprite_pipe,
        wire_pipe,
        ui_vbo,
        ui_ibo,
        wire_vbo,
        args,
        output,
    );
}
