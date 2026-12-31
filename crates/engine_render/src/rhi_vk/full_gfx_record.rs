//! Single-command-buffer recording for the unified `StoneAge Ultra` Full Graphics Pipeline.

use crate::passes::ScreenSpaceGiConfig;
use crate::rhi_vk::arena::GeometryArena;
use crate::rhi_vk::bindless::{GBufferPushConstants, GlobalBindlessTable, as_pod_bytes};
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::full_gfx_config::{FullGraphicsRuntimeConfig, SurfaceArchetype};
use crate::rhi_vk::full_gfx_gbuffer::record_gbuffer_6_archetypes;
use crate::rhi_vk::full_gfx_history::record_copy_image_2d;
use crate::rhi_vk::full_gfx_present::{record_overlay_and_present, record_particles_and_fx_hdr};
use crate::rhi_vk::full_gfx_record_env::{record_bake_ultra_luts_once, record_froxel_and_atmo};
use crate::rhi_vk::full_gfx_setup::FullGraphicsTargets;
use crate::rhi_vk::full_gfx_types::FullGfxOutput;
use crate::rhi_vk::gbuffer_targets::GBufferPipeline;
use crate::rhi_vk::ibl_probe_ultra::UltraIblProbe;
use crate::rhi_vk::overlay_setup::{DebugWireGpuPipe, Sprite2dGpuPipe};
use crate::rhi_vk::particles_setup::{FxTranslucentPipe, ParticleComputePipe};
use crate::rhi_vk::postfx_pass::PostFxChainConfig;
use crate::rhi_vk::postfx_record::record_postfx_from_hdr;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::shadow_pass::{ShadowAtlasPass, ShadowUniformGpu};
use crate::rhi_vk::skinned_arena::SkinnedGeometryArena;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

pub(crate) struct FullGfxRecordArgs<'a> {
    pub inst_count: u32,
    pub gbuffer_buckets: [(u32, u32); SurfaceArchetype::GBUFFER_COUNT],
    pub water_range: (u32, u32),
    pub translucent_range: (u32, u32),
    pub decal_count: u32,
    pub frame_index: u32,
    pub sun_dir: [f32; 3],
    pub sun_intensity: f32,
    pub moon_dir: [f32; 3],
    pub time_sec: f32,
    pub cam_right: [f32; 3],
    pub cam_up: [f32; 3],
    pub view_proj_cam_rel: [[f32; 4]; 4],
    pub particle_count: u32,
    pub ribbon_vert_count: u32,
    pub ui_idx_count: u32,
    pub wire_vert_count: u32,
    pub styled_ui_quads: &'a [crate::rhi_vk::StyledUiQuadGpu],
    pub jitter_ndc: [f32; 2],
    pub gi_cfg: &'a ScreenSpaceGiConfig,
    pub postfx_cfg: &'a PostFxChainConfig,
    pub runtime_cfg: &'a FullGraphicsRuntimeConfig,
    pub shadow_uniform: &'a ShadowUniformGpu,
    pub env_celestial: crate::rhi_vk::full_gfx_ultra_setup::CelestialEnvPc,
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_full_gfx_frame(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    t: &mut FullGraphicsTargets,
    bindless: &GlobalBindlessTable,
    static_arena: &GeometryArena,
    skinned_arena: &SkinnedGeometryArena,
    shadow_indirect_buf: vk::Buffer,
    gbuf_pipes: &[GBufferPipeline; SurfaceArchetype::GBUFFER_COUNT],
    shadow: &ShadowAtlasPass,
    ibl: &mut UltraIblProbe,
    particle_pipe: &ParticleComputePipe,
    fx_pipe_hdr: &FxTranslucentPipe,
    particle_vbo: vk::Buffer,
    ribbon_vbo: vk::Buffer,
    sprite_pipe: &Sprite2dGpuPipe,
    ui_comp_pipe: &crate::rhi_vk::ui_component_pipe::UiComponentGpuPipe,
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
    let rcfg = args.runtime_cfg;

    record_bake_ultra_luts_once(d, cmd, t, ibl);

    // 1. 2-Pass Hi-Z Cull + 6-Archetype 4-MRT G-Buffer
    let p = profiler.begin_pass(d, cmd, "hiz_cull_pass1");
    t.culler.record_cull_pass1(d, cmd, &args.gbuffer_buckets);
    profiler.end_pass(d, cmd, p);

    let gb_pc = GBufferPushConstants {
        archetype_flags: 0,
        frame_index: args.frame_index,
        dither_override: 0.0,
        pad: 0.0,
    };
    let p = profiler.begin_pass(d, cmd, "gbuffer_6arch_pass1");
    record_gbuffer_6_archetypes(
        d,
        cmd,
        &t.gbuffer,
        gbuf_pipes,
        bindless,
        static_arena,
        skinned_arena,
        t.culler.indirect_pass1.buffer,
        t.culler.counter_buf.buffer,
        0,
        &args.gbuffer_buckets,
        t.culler.draw_indirect_count_supported,
        false,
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
    let p = profiler.begin_pass(d, cmd, "generate_min_z_chain");
    t.culler.record_build_hiz_chain(d, cmd, iw, ih);
    profiler.end_pass(d, cmd, p);

    if rcfg.enable_hiz_occlusion && args.frame_index > 0 {
        let p = profiler.begin_pass(d, cmd, "hiz_cull_pass2");
        t.culler
            .record_cull_pass2(d, cmd, &args.gbuffer_buckets, args.inst_count);
        profiler.end_pass(d, cmd, p);

        let p = profiler.begin_pass(d, cmd, "gbuffer_6arch_pass2");
        record_gbuffer_6_archetypes(
            d,
            cmd,
            &t.gbuffer,
            gbuf_pipes,
            bindless,
            static_arena,
            skinned_arena,
            t.culler.indirect_pass2.buffer,
            t.culler.counter_buf.buffer,
            32,
            &args.gbuffer_buckets,
            t.culler.draw_indirect_count_supported,
            true,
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
        t.culler.record_build_hiz_chain(d, cmd, iw, ih);
    }
    t.culler.record_copy_counters_readback(d, cmd);

    // 2. 4-Cascade CSM + 8-Light DPSM Shadow Atlases
    let p = profiler.begin_pass(d, cmd, "shadow_csm_dpsm");
    shadow.record_shadows_with_cmds(
        d,
        cmd,
        bindless,
        static_arena,
        skinned_arena,
        shadow_indirect_buf,
        &args.gbuffer_buckets,
        args.shadow_uniform,
    );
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

    // 3. Deferred Decals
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
        t.ultra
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

    // 4. Dynamic Sky Cubemap IBL (5 mips) + 3D Clustered Lights + 2D IFFT Ocean Sim
    let p = profiler.begin_pass(d, cmd, "dynamic_ibl_5mip");
    ibl.record_update(
        d,
        cmd,
        args.sun_dir,
        args.sun_intensity,
        args.moon_dir,
        0.35,
    );
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "cluster_cull_lights");
    t.cluster.record_cull(d, cmd);
    profiler.end_pass(d, cmd, p);

    if rcfg.enable_ocean {
        let wind_spd = crate::rhi_vk::stoneage_ultra_constants::OCEAN_WIND_SPEED
            + rcfg.wind_strength * 14.0
            + rcfg.rain_intensity * 10.0;
        let p = profiler.begin_pass(d, cmd, "fft_ocean_ifft_256");
        t.ocean.record_simulate_ifft(
            d,
            cmd,
            args.time_sec,
            wind_spd,
            rcfg.wind_dir,
            rcfg.ocean_choppiness,
            rcfg.rain_intensity,
        );
        profiler.end_pass(d, cmd, p);
    }

    // 5. GTAO/Bent-Normal + Temporal SSR + Temporal 1-Bounce SSGI + Linear-HDR Deferred
    for img in [
        t.ultra.gtao_img.image,
        t.ultra.ssr_img.image,
        t.ultra.ssgi_img.image,
        t.ultra.lit_img.image,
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
    t.ultra
        .gtao_stage
        .dispatch(d, cmd, as_pod_bytes(&gpc), iw, ih);
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "ssr_trace_temporal");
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
    t.ultra
        .ssr_stage
        .dispatch(d, cmd, as_pod_bytes(&spc), iw, ih);
    profiler.end_pass(d, cmd, p);

    let p = profiler.begin_pass(d, cmd, "ssgi_trace_temporal");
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
    t.ultra
        .ssgi_stage
        .dispatch(d, cmd, as_pod_bytes(&ipc), iw, ih);
    profiler.end_pass(d, cmd, p);

    for img in [
        t.ultra.gtao_img.image,
        t.ultra.ssr_img.image,
        t.ultra.ssgi_img.image,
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

    let p = profiler.begin_pass(d, cmd, "deferred_lighting_ultra");
    t.ultra.lit_stage.dispatch(d, cmd, &[], iw, ih);
    profiler.end_pass(d, cmd, p);
    barrier_color(
        d,
        cmd,
        t.ultra.lit_img.image,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        rd,
        comp,
    );

    record_copy_image_2d(
        d,
        cmd,
        t.ultra.ssr_img.image,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        t.ultra.ssr_history.image,
        iw,
        ih,
        1,
    );
    record_copy_image_2d(
        d,
        cmd,
        t.ultra.ssgi_img.image,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        t.ultra.ssgi_history.image,
        iw,
        ih,
        1,
    );

    // 6. Forward Ocean Water & Refractive Solids (blend over lit opaque HDR scene)
    if (rcfg.enable_ocean && args.water_range.1 > 0) || args.translucent_range.1 > 0 {
        let p = profiler.begin_pass(d, cmd, "water_refractive_fwd");
        if rcfg.enable_ocean && args.water_range.1 > 0 {
            t.ocean.record_render_water(
                d,
                cmd,
                t.ultra.lit_img.image,
                t.ultra.lit_img.view,
                t.gbuffer.depth.image,
                t.gbuffer.depth.view,
                iw,
                ih,
                bindless,
                static_arena,
                shadow_indirect_buf,
                args.water_range.0,
                args.water_range.1,
            );
        }
        if args.translucent_range.1 > 0 {
            t.ocean.record_render_water(
                d,
                cmd,
                t.ultra.lit_img.image,
                t.ultra.lit_img.view,
                t.gbuffer.depth.image,
                t.gbuffer.depth.view,
                iw,
                ih,
                bindless,
                static_arena,
                shadow_indirect_buf,
                args.translucent_range.0,
                args.translucent_range.1,
            );
        }
        profiler.end_pass(d, cmd, p);
    }

    // 7. Froxel Volumetric Fog + Multi-Scatter Sky & Volumetric Clouds + prev_scene_hdr mips
    record_froxel_and_atmo(d, cmd, profiler, t, args);

    // 8. GPU Compute Particles + HDR Translucent Ribbon Trail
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

    // 9. Post-FX Chain (1.0x TAA+RCAS / Bloom / GodRays / AutoExp / AgX+ACES+LUT8 / Outline / Retro)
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

    // 10. Optional 1.0x Live AOV Inspector + Native 1.0x UI/Text Overlay + Present
    record_overlay_and_present(
        d,
        cmd,
        profiler,
        t,
        sprite_pipe,
        ui_comp_pipe,
        wire_pipe,
        ui_vbo,
        ui_ibo,
        wire_vbo,
        args,
        output,
    );
}
