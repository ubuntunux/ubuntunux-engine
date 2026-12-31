//! Per-frame UBO/SSBO upload preparation for `FullGraphicsRuntime`.

use crate::passes::DeferredLightingUniform;
use crate::rhi::RenderError;
use crate::rhi_vk::bindless::{GlobalFrameUniform, as_pod_bytes};
use crate::rhi_vk::cluster_lights::ClusterUniformGpu;
use crate::rhi_vk::deferred_setup::GiCameraUbo;
use crate::rhi_vk::env_scene_setup::SkyCompositeUniform;
use crate::rhi_vk::full_gfx_config::FullGraphicsRuntimeConfig;
use crate::rhi_vk::full_gfx_defaults::{default_arena_decals, default_forge_lights};
use crate::rhi_vk::full_gfx_setup::{
    FULL_GFX_MAX_DECALS, FULL_GFX_MAX_LIGHTS, FullGraphicsTargets,
};
use crate::rhi_vk::full_gfx_types::FullGraphicsFrameExtras;
use crate::rhi_vk::full_gfx_ultra_setup::UltraLightParamsGpu;
use crate::rhi_vk::hiz_culler_ultra::CullUniformUltra;
use crate::rhi_vk::ibl_probe_ultra::IBL_PREFILTER_MIPS;
use crate::rhi_vk::shadow_pass::{ShadowAtlasPass, ShadowUniformGpu};
use core_math::Vec3;
use core_schema::RenderFramePacket;

pub(crate) struct PreparedFrameUniforms {
    pub decal_count: u32,
    pub shadow_uniform: ShadowUniformGpu,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn upload_frame_uniforms(
    dev: &ash::Device,
    t: &FullGraphicsTargets,
    shadow: &ShadowAtlasPass,
    config: &FullGraphicsRuntimeConfig,
    extras: &FullGraphicsFrameExtras,
    packet: &RenderFramePacket,
    frame_ubo: &GlobalFrameUniform,
    vp_cols: [[f32; 4]; 4],
    prev_vp_cols: [[f32; 4]; 4],
    inv_vp_cols: [[f32; 4]; 4],
    inv_proj_cols: [[f32; 4]; 4],
    frustum_planes: [[f32; 4]; 6],
    sun: Vec3,
    moon: Vec3,
    cam_pos: Vec3,
    time_sec: f32,
    frame_index: u64,
) -> Result<PreparedFrameUniforms, RenderError> {
    let (iw, ih) = (t.int_w, t.int_h);
    let cull_u = CullUniformUltra {
        prev_view_proj: prev_vp_cols,
        curr_view_proj: vp_cols,
        frustum_planes,
        hiz_dims: [
            t.culler.hiz_w,
            t.culler.hiz_h,
            t.culler.mip_levels.saturating_sub(1),
            u32::from(config.enable_hiz_occlusion && t.culler.hiz_initialized && frame_index > 0),
        ],
        z_cfg: [packet.camera.near.max(0.05), 0.0, 0.0, 0.0],
    };
    t.culler
        .cull_ubo
        .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&cull_u)))?;

    let decals = if extras.decals.is_empty() {
        default_arena_decals(cam_pos)
    } else {
        extras.decals.clone()
    };
    let lights = if extras.lights.is_empty() {
        default_forge_lights(cam_pos, time_sec)
    } else {
        extras.lights.clone()
    };
    let decal_count = decals.len().min(FULL_GFX_MAX_DECALS);
    let light_count = lights.len().min(FULL_GFX_MAX_LIGHTS);
    t.ultra
        .decal_cam_ubo
        .write_bytes(dev, as_pod_bytes(&inv_vp_cols))?;
    if decal_count > 0 {
        t.ultra
            .decal_ssbo
            .write_bytes(dev, as_pod_bytes(&decals[..decal_count]))?;
    }
    let gi_cam = GiCameraUbo {
        view_cam_rel: frame_ubo.view_cam_rel,
        inv_view_proj_cam_rel: inv_vp_cols,
        view_proj_cam_rel: vp_cols,
    };
    t.ultra
        .gi_cam_ubo
        .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&gi_cam)))?;

    let shadow_uniform = ShadowAtlasPass::build_shadow_uniform(
        sun,
        &lights[..light_count],
        config.csm_cascade_count,
        config.enable_pcss,
        config.enable_dpsm,
        config.enable_contact_shadow,
    );
    shadow
        .shadow_ubo
        .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&shadow_uniform)))?;

    let clu_u = ClusterUniformGpu {
        view_cam_rel: frame_ubo.view_cam_rel,
        inv_proj: inv_proj_cols,
        screen_z_cfg: [
            iw as f32,
            ih as f32,
            packet.camera.near.max(0.05),
            packet.camera.far.max(100.0),
        ],
        counts: [light_count as u32, 0, 0, 0],
    };
    t.cluster
        .ubo
        .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&clu_u)))?;

    let wetness = packet
        .environment
        .wetness
        .max(config.wetness)
        .clamp(0.0, 1.0);
    let rain_int = packet
        .environment
        .rain_intensity
        .max(config.rain_intensity)
        .clamp(0.0, 1.0);
    let moon_phase = packet.environment.moon_phase.clamp(0.0, 1.0);
    let eclipse_totality = packet
        .environment
        .eclipse_totality
        .max(config.eclipse_totality)
        .clamp(0.0, 1.0);
    let gb = packet.environment.ground_bounce_albedo;

    let ultra_p = UltraLightParamsGpu {
        style_flags: [
            f32::from(config.enable_half_lambert),
            f32::from(config.enable_shadow_tint),
            f32::from(config.enable_rim_light),
            f32::from(config.enable_foliage_sss),
        ],
        ocean_caustics: [
            f32::from(config.enable_ocean && config.enable_ocean_caustics),
            config.sea_level_y,
            time_sec,
            cam_pos.y,
        ],
        cluster_z: [
            packet.camera.near.max(0.05),
            packet.camera.far.max(100.0),
            (IBL_PREFILTER_MIPS - 1) as f32,
            0.0,
        ],
        cam_world_pos: [cam_pos.x, cam_pos.y, cam_pos.z, 0.0],
        weather_params: [wetness, rain_int, config.wind_strength, moon_phase],
        ground_bounce_sky: [gb[0], gb[1], gb[2], eclipse_totality],
    };
    t.ultra
        .ultra_params_ubo
        .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&ultra_p)))?;

    let night_factor = (1.0 - ((sun.y + 0.08) / 0.22).clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let moon_int = 0.85 * night_factor;
    let sun_col = packet.environment.sun_color;
    let moon_col = packet.environment.moon_color;

    let lit_ubo = DeferredLightingUniform {
        view_proj_cam_rel: vp_cols,
        inv_view_proj_cam_rel: inv_vp_cols,
        sun_dir_intensity: [
            sun.x,
            sun.y,
            sun.z,
            packet.environment.sun_intensity.max(0.0),
        ],
        sun_color_exposure: [sun_col[0], sun_col[1], sun_col[2], config.manual_exposure],
        moon_dir_intensity: [moon.x, moon.y, moon.z, moon_int],
        moon_color_ibl: [moon_col[0], moon_col[1], moon_col[2], 0.65],
        screen_size_inv: frame_ubo.screen_size_inv,
        gi_flags: [
            if config.enable_gtao { 1.0 } else { 0.0 },
            if config.enable_ssr { 0.88 } else { 0.0 },
            if config.enable_ssgi { 0.78 } else { 0.0 },
            1.8,
        ],
        light_count: light_count as u32,
        enable_contact_shadow: u32::from(config.enable_contact_shadow),
        debug_view: 0,
        pad: 0,
    };
    t.ultra
        .lit_ubo
        .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&lit_ubo)))?;
    if light_count > 0 {
        t.ultra
            .light_ssbo
            .write_bytes(dev, as_pod_bytes(&lights[..light_count]))?;
    }

    let sky_ubo = SkyCompositeUniform {
        inv_view_proj_cam_rel: inv_vp_cols,
        sun_dir_intensity: [
            sun.x,
            sun.y,
            sun.z,
            packet.environment.sun_intensity.max(0.0),
        ],
        moon_dir_intensity: [moon.x, moon.y, moon.z, 0.42 + 0.58 * night_factor],
        sky_params: [
            if config.enable_clouds {
                packet.environment.cloud_coverage
            } else {
                0.0
            },
            1.0,
            time_sec,
            if config.enable_volumetric_fog || config.enable_height_fog {
                1.0
            } else {
                0.0
            },
        ],
        screen_size_inv: frame_ubo.screen_size_inv,
        camera_params: [
            packet.camera.near.max(0.05),
            packet.camera.far.max(100.0),
            0.0022,
            0.76,
        ],
    };
    t.fx.sky_ubo
        .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&sky_ubo)))?;

    Ok(PreparedFrameUniforms {
        decal_count: decal_count as u32,
        shadow_uniform,
    })
}

pub(crate) struct CameraPrep {
    pub view: nalgebra::Matrix4<f32>,
    pub vp_cols: [[f32; 4]; 4],
    pub prev_vp_cols: [[f32; 4]; 4],
    pub inv_vp_cols: [[f32; 4]; 4],
    pub inv_proj_cols: [[f32; 4]; 4],
    pub frustum_planes: [[f32; 4]; 6],
    pub jitter_ndc: [f32; 2],
    pub sun_uv: [f32; 2],
    pub sun: Vec3,
    pub moon: Vec3,
    pub frame_ubo: GlobalFrameUniform,
}

pub(crate) fn prepare_camera_frame(
    packet: &RenderFramePacket,
    config: &FullGraphicsRuntimeConfig,
    prev_view_proj: &mut Option<[[f32; 4]; 4]>,
    iw: u32,
    ih: u32,
    frame_index: u64,
    time_sec: f32,
) -> CameraPrep {
    use crate::capture::compute_camera_relative_matrices;
    use crate::rhi_vk::full_gfx_types::{
        cols_to_mat4, extract_frustum_planes_lh_rev_z, mat4_to_cols,
    };
    use crate::upscaler::halton_2_3_jitter_ndc;
    use core_math::safe_normalize;

    let (view, unjittered_vp) =
        compute_camera_relative_matrices(&packet.camera, Some((iw as f32) / (ih as f32)));
    let jitter_ndc = halton_2_3_jitter_ndc(frame_index as u32, iw, ih);
    let mut jittered_vp = unjittered_vp;
    for c in 0..4 {
        jittered_vp[(0, c)] += jitter_ndc[0] * jittered_vp[(3, c)];
        jittered_vp[(1, c)] += jitter_ndc[1] * jittered_vp[(3, c)];
    }
    let vp_cols = mat4_to_cols(&jittered_vp);
    let prev_vp_cols = prev_view_proj.unwrap_or(vp_cols);
    *prev_view_proj = Some(vp_cols);
    let inv_vp_cols = jittered_vp
        .try_inverse()
        .map(|m| mat4_to_cols(&m))
        .unwrap_or_else(|| mat4_to_cols(&nalgebra::Matrix4::identity()));
    let proj = unjittered_vp
        * view
            .try_inverse()
            .unwrap_or_else(nalgebra::Matrix4::identity);
    let inv_proj_cols = proj
        .try_inverse()
        .map(|m| mat4_to_cols(&m))
        .unwrap_or_else(|| mat4_to_cols(&nalgebra::Matrix4::identity()));
    let frustum_planes = extract_frustum_planes_lh_rev_z(&unjittered_vp);

    let sun = safe_normalize(&packet.environment.sun_direction);
    let moon = safe_normalize(&Vec3::new(-sun.x, (-sun.y).max(0.18), -sun.z));
    let cam_pos = packet.camera.position;

    let frame_ubo = GlobalFrameUniform {
        view_proj_cam_rel: vp_cols,
        prev_view_proj_cam_rel: prev_vp_cols,
        view_cam_rel: mat4_to_cols(&view),
        sun_dir_intensity: [sun.x, sun.y, sun.z, packet.environment.sun_intensity],
        camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, time_sec],
        jitter_curr_prev: [jitter_ndc[0], jitter_ndc[1], 0.0, 0.0],
        wind_dir_strength: [
            config.wind_dir[0],
            1.15,
            config.wind_dir[1],
            config.wind_strength,
        ],
        screen_size_inv: [iw as f32, ih as f32, 1.0 / iw as f32, 1.0 / ih as f32],
    };

    let sun_clip = cols_to_mat4(&vp_cols)
        * nalgebra::Vector4::new(sun.x * 50.0, sun.y * 50.0, sun.z * 50.0, 1.0);
    let sun_uv = if sun_clip.w > 0.01 {
        [
            (sun_clip.x / sun_clip.w * 0.5 + 0.5).clamp(0.0, 1.0),
            (sun_clip.y / sun_clip.w * 0.5 + 0.5).clamp(0.0, 1.0),
        ]
    } else {
        [0.72, 0.24]
    };

    CameraPrep {
        view,
        vp_cols,
        prev_vp_cols,
        inv_vp_cols,
        inv_proj_cols,
        frustum_planes,
        jitter_ndc,
        sun_uv,
        sun,
        moon,
        frame_ubo,
    }
}

pub(crate) struct OverlayUploadCounts {
    pub ribbon_count: u32,
    pub ui_idx_count: u32,
    pub wire_count: u32,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn upload_overlays_and_fx(
    ctx: &crate::rhi_vk::context::VkContext,
    extras: &mut FullGraphicsFrameExtras,
    packet: &RenderFramePacket,
    particle_ssbo: &crate::rhi_vk::resources::GpuBuffer,
    burst_cursor: &mut usize,
    ribbon_vbo: &crate::rhi_vk::resources::GpuBuffer,
    font_atlas: &mut Option<crate::font::DynamicFontAtlas>,
    white_uv: &mut [f32; 4],
    sprite_pipe: &crate::rhi_vk::overlay_setup::Sprite2dGpuPipe,
    ui_atlas: &mut crate::rhi_vk::resources::GpuImage,
    ui_vbo: &crate::rhi_vk::resources::GpuBuffer,
    ui_ibo: &crate::rhi_vk::resources::GpuBuffer,
    wire_vbo: &crate::rhi_vk::resources::GpuBuffer,
    cam_pos: Vec3,
    time_sec: f32,
) -> Result<OverlayUploadCounts, RenderError> {
    use crate::rhi_vk::full_gfx_defaults::{
        build_aura_ribbon_verts, rebuild_overlay_mesh, upload_particle_bursts,
    };
    use crate::rhi_vk::resources::GpuImage;

    let dev = &ctx.device;
    if !extras.particle_bursts.is_empty() {
        let bursts = std::mem::take(&mut extras.particle_bursts);
        upload_particle_bursts(dev, particle_ssbo, bursts, burst_cursor, cam_pos);
    }
    let mut ribbon = build_aura_ribbon_verts(cam_pos, time_sec);
    ribbon.extend_from_slice(&extras.custom_ribbon_verts);
    let ribbon_count = ribbon.len().min(1024);
    if ribbon_count > 0 {
        ribbon_vbo.write_bytes(dev, as_pod_bytes(&ribbon[..ribbon_count]))?;
    }

    let mut ui_idx_count = 0u32;
    let (verts, indices, new_tex) = rebuild_overlay_mesh(
        font_atlas.as_mut(),
        white_uv,
        &extras.hud_title,
        &extras.hud_subline,
        &extras.extra_hud_labels,
        &packet.ui_primitives,
        &packet.sprites_2d,
    );
    if let Some(tex) = new_tex {
        let gpu = GpuImage::upload_texture(ctx, &tex)?;
        sprite_pipe.bind_atlas(dev, gpu.view);
        let mut old = std::mem::replace(ui_atlas, gpu);
        old.destroy(dev);
    }
    let (vc, ic) = (verts.len().min(4096), indices.len().min(6144));
    if vc > 0 && ic > 0 {
        ui_vbo.write_bytes(dev, as_pod_bytes(&verts[..vc]))?;
        ui_ibo.write_bytes(dev, as_pod_bytes(&indices[..ic]))?;
        ui_idx_count = ic as u32;
    }
    let wire_count = extras.debug_wires.len().min(2048);
    if wire_count > 0 {
        wire_vbo.write_bytes(dev, as_pod_bytes(&extras.debug_wires[..wire_count]))?;
    }
    Ok(OverlayUploadCounts {
        ribbon_count: ribbon_count as u32,
        ui_idx_count,
        wire_count: wire_count as u32,
    })
}

pub(crate) struct FullGfxFxUi {
    pub particle_pipe: crate::rhi_vk::particles_setup::ParticleComputePipe,
    pub fx_pipe_hdr: crate::rhi_vk::particles_setup::FxTranslucentPipe,
    pub particle_ssbo: crate::rhi_vk::resources::GpuBuffer,
    pub particle_vbo: crate::rhi_vk::resources::GpuBuffer,
    pub ribbon_vbo: crate::rhi_vk::resources::GpuBuffer,
    pub sprite_pipe: crate::rhi_vk::overlay_setup::Sprite2dGpuPipe,
    pub ui_comp_pipe: crate::rhi_vk::ui_component_pipe::UiComponentGpuPipe,
    pub wire_pipe: crate::rhi_vk::overlay_setup::DebugWireGpuPipe,
    pub ui_atlas: crate::rhi_vk::resources::GpuImage,
    pub ui_vbo: crate::rhi_vk::resources::GpuBuffer,
    pub ui_ibo: crate::rhi_vk::resources::GpuBuffer,
    pub wire_vbo: crate::rhi_vk::resources::GpuBuffer,
    pub font_atlas: Option<crate::font::DynamicFontAtlas>,
    pub white_uv: [f32; 4],
}

impl FullGfxFxUi {
    pub(crate) fn create(
        ctx: &crate::rhi_vk::context::VkContext,
        blobs: &crate::rhi_vk::full_gfx_types::FullGraphicsShaderBlobs,
    ) -> Result<Self, RenderError> {
        use crate::passes::{DebugWireVertex, FxVertex, GpuParticleState};
        use crate::rhi_vk::full_gfx_defaults::{
            MAX_PARTICLES, build_ambient_embers, init_hud_atlas,
        };
        use crate::rhi_vk::overlay_setup::{DebugWireGpuPipe, Sprite2dGpuPipe};
        use crate::rhi_vk::particles_setup::{FxTranslucentPipe, ParticleComputePipe};
        use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
        use crate::sprite2d::Sprite2dVertex;
        use ash::vk;

        let dev = &ctx.device;
        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let particle_pipe = ParticleComputePipe::create(dev, &blobs.particle_sim_spv)?;
        let fx_pipe_hdr = FxTranslucentPipe::create_with_format(
            dev,
            &blobs.fx_translucent,
            vk::Format::R16G16B16A16_SFLOAT,
        )?;
        let particle_ssbo = GpuBuffer::create(
            ctx,
            (MAX_PARTICLES * std::mem::size_of::<GpuParticleState>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host,
        )?;
        let particle_vbo = GpuBuffer::create(
            ctx,
            (MAX_PARTICLES * 6 * std::mem::size_of::<FxVertex>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::VERTEX_BUFFER,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        particle_ssbo.write_bytes(dev, as_pod_bytes(&build_ambient_embers()))?;
        particle_pipe.bind_buffers(dev, particle_ssbo.buffer, particle_vbo.buffer);

        let ribbon_vbo = GpuBuffer::create(
            ctx,
            (1024 * std::mem::size_of::<FxVertex>()) as u64,
            vk::BufferUsageFlags::VERTEX_BUFFER,
            host,
        )?;
        let sprite_pipe = Sprite2dGpuPipe::create(ctx, &blobs.sprite_2d)?;
        let ui_comp_pipe =
            crate::rhi_vk::ui_component_pipe::UiComponentGpuPipe::create(ctx, &blobs.ui_component)?;
        let wire_pipe = DebugWireGpuPipe::create(dev, &blobs.debug_wire)?;
        let ui_vbo = GpuBuffer::create(
            ctx,
            (4096 * std::mem::size_of::<Sprite2dVertex>()) as u64,
            vk::BufferUsageFlags::VERTEX_BUFFER,
            host,
        )?;
        let ui_ibo = GpuBuffer::create(
            ctx,
            (6144 * std::mem::size_of::<u32>()) as u64,
            vk::BufferUsageFlags::INDEX_BUFFER,
            host,
        )?;
        let wire_vbo = GpuBuffer::create(
            ctx,
            (2048 * std::mem::size_of::<DebugWireVertex>()) as u64,
            vk::BufferUsageFlags::VERTEX_BUFFER,
            host,
        )?;
        let (font_atlas, white_uv, init_atlas_tex) = init_hud_atlas();
        let ui_atlas = GpuImage::upload_texture(ctx, &init_atlas_tex)?;
        sprite_pipe.bind_atlas(dev, ui_atlas.view);

        Ok(Self {
            particle_pipe,
            fx_pipe_hdr,
            particle_ssbo,
            particle_vbo,
            ribbon_vbo,
            sprite_pipe,
            ui_comp_pipe,
            wire_pipe,
            ui_atlas,
            ui_vbo,
            ui_ibo,
            wire_vbo,
            font_atlas,
            white_uv,
        })
    }

    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        for b in [
            &mut self.wire_vbo,
            &mut self.ui_ibo,
            &mut self.ui_vbo,
            &mut self.ribbon_vbo,
            &mut self.particle_vbo,
            &mut self.particle_ssbo,
        ] {
            b.destroy(dev);
        }
        self.ui_atlas.destroy(dev);
        self.wire_pipe.destroy(dev);
        self.ui_comp_pipe.destroy(dev);
        self.sprite_pipe.destroy(dev);
        self.fx_pipe_hdr.destroy(dev);
        self.particle_pipe.destroy(dev);
    }
}
