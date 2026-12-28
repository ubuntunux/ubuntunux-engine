//! Unified real-time Full Graphics Pipeline runtime owned by `VkRenderer` when enabled.

use crate::capture::compute_camera_relative_matrices;
use crate::font::DynamicFontAtlas;
use crate::passes::{DebugWireVertex, DeferredLightingUniform, FxVertex, GpuParticleState};
use crate::procedural::build_procedural_box_mesh;
use crate::rhi::{CpuMeshData, CpuTextureData, MaterialParams, RenderError};
use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{
    GlobalBindlessTable, GlobalFrameUniform, MaterialDataGpu, SHADING_DEFAULT_LIT, as_pod_bytes,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_setup::GiCameraUbo;
use crate::rhi_vk::env_scene_setup::SkyCompositeUniform;
use crate::rhi_vk::full_gfx_defaults::{
    MAX_PARTICLES, build_ambient_embers, build_aura_ribbon_verts, build_instance_list,
    default_arena_decals, default_forge_lights, init_hud_atlas, rebuild_overlay_mesh,
    upload_particle_bursts,
};
use crate::rhi_vk::full_gfx_record::{FullGfxRecordArgs, record_full_gfx_frame};
use crate::rhi_vk::full_gfx_setup::{
    FULL_GFX_MAX_DECALS, FULL_GFX_MAX_INSTANCES, FULL_GFX_MAX_LIGHTS, FullGraphicsTargets,
};
use crate::rhi_vk::full_gfx_types::{
    FullGfxOutput, FullGraphicsFrameExtras, FullGraphicsShaderBlobs, cols_to_mat4,
    default_all_enabled_gi_config, default_all_enabled_postfx_config,
    extract_frustum_planes_lh_rev_z, mat4_to_cols,
};
use crate::rhi_vk::gbuffer_targets::GBufferPipeline;
use crate::rhi_vk::ibl_probe::DynamicCubemapIbl;
use crate::rhi_vk::overlay_setup::{DebugWireGpuPipe, Sprite2dGpuPipe};
use crate::rhi_vk::particles_setup::{FxTranslucentPipe, ParticleComputePipe};
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::sprite2d::Sprite2dVertex;
use crate::upscaler::halton_2_3_jitter_ndc;
use ash::vk;
use core_ids::AssetGuid;
use core_math::{Vec3, safe_normalize};
use core_schema::RenderFramePacket;
use std::collections::BTreeMap;

const MAX_RIBBON_VERTS: usize = 1024;
const MAX_UI_VERTS: usize = 4096;
const MAX_UI_INDICES: usize = 6144;
const MAX_WIRE_VERTS: usize = 2048;
const MAX_MATERIALS: usize = 128;

pub(crate) struct FullGraphicsRuntime {
    blobs: FullGraphicsShaderBlobs,
    bindless: GlobalBindlessTable,
    arena: GeometryArena,
    gbuf_pipe: GBufferPipeline,
    ibl: DynamicCubemapIbl,
    particle_pipe: ParticleComputePipe,
    fx_pipe_hdr: FxTranslucentPipe,
    particle_ssbo: GpuBuffer,
    particle_vbo: GpuBuffer,
    ribbon_vbo: GpuBuffer,
    sprite_pipe: Sprite2dGpuPipe,
    wire_pipe: DebugWireGpuPipe,
    ui_atlas: GpuImage,
    ui_vbo: GpuBuffer,
    ui_ibo: GpuBuffer,
    wire_vbo: GpuBuffer,
    t: FullGraphicsTargets,
    mesh_slices: BTreeMap<AssetGuid, MeshArenaSlice>,
    tex_slots: BTreeMap<AssetGuid, u32>,
    tex_images: Vec<GpuImage>,
    mat_slots: BTreeMap<AssetGuid, (u32, MaterialParams, Option<AssetGuid>)>,
    mat_list: Vec<MaterialDataGpu>,
    fallback_mesh_slice: MeshArenaSlice,
    fallback_mat_slot: u32,
    prev_view_proj: Option<[[f32; 4]; 4]>,
    prev_models: BTreeMap<u64, [[f32; 4]; 4]>,
    frame_index: u64,
    burst_cursor: usize,
    extras: FullGraphicsFrameExtras,
    font_atlas: Option<DynamicFontAtlas>,
    white_uv: [f32; 4],
}

impl FullGraphicsRuntime {
    pub(crate) fn create(
        ctx: &VkContext,
        disp_w: u32,
        disp_h: u32,
        blobs: FullGraphicsShaderBlobs,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let bindless = GlobalBindlessTable::create(ctx, FULL_GFX_MAX_INSTANCES, MAX_MATERIALS, 64)?;
        let arena = GeometryArena::create(ctx, 262_144, 524_288)?;
        let gbuf_pipe = GBufferPipeline::create(dev, bindless.set_layout, &blobs.gbuffer_standard)?;
        let ibl = DynamicCubemapIbl::create(
            ctx,
            64,
            32,
            64,
            &blobs.blend_cube_spv,
            "main",
            &blobs.convolve_cube_spv,
            "main",
            &blobs.prefilter_cube_spv,
            "main",
        )?;
        let t = FullGraphicsTargets::create(ctx, disp_w, disp_h, &ibl, &blobs)?;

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
        let seed = build_ambient_embers();
        particle_ssbo.write_bytes(dev, as_pod_bytes(&seed))?;
        particle_pipe.bind_buffers(dev, particle_ssbo.buffer, particle_vbo.buffer);

        let ribbon_vbo = GpuBuffer::create(
            ctx,
            (MAX_RIBBON_VERTS * std::mem::size_of::<FxVertex>()) as u64,
            vk::BufferUsageFlags::VERTEX_BUFFER,
            host,
        )?;

        let sprite_pipe = Sprite2dGpuPipe::create(ctx, &blobs.sprite_2d)?;
        let wire_pipe = DebugWireGpuPipe::create(dev, &blobs.debug_wire)?;
        let ui_vbo = GpuBuffer::create(
            ctx,
            (MAX_UI_VERTS * std::mem::size_of::<Sprite2dVertex>()) as u64,
            vk::BufferUsageFlags::VERTEX_BUFFER,
            host,
        )?;
        let ui_ibo = GpuBuffer::create(
            ctx,
            (MAX_UI_INDICES * std::mem::size_of::<u32>()) as u64,
            vk::BufferUsageFlags::INDEX_BUFFER,
            host,
        )?;
        let wire_vbo = GpuBuffer::create(
            ctx,
            (MAX_WIRE_VERTS * std::mem::size_of::<DebugWireVertex>()) as u64,
            vk::BufferUsageFlags::VERTEX_BUFFER,
            host,
        )?;

        let (font_atlas, white_uv, init_atlas_tex) = init_hud_atlas();
        let ui_atlas = GpuImage::upload_texture(ctx, &init_atlas_tex)?;
        sprite_pipe.bind_atlas(dev, ui_atlas.view);

        let mut arena = arena;
        let fallback_mesh_slice =
            arena.append_mesh(ctx, &build_procedural_box_mesh([0.5, 0.5, 0.5], 0.5))?;
        let mat_list = vec![MaterialDataGpu {
            base_color_factor: [0.85, 0.85, 0.9, 1.0],
            pbr_shading: [0.55, 0.1, 1.0, SHADING_DEFAULT_LIT],
            ..MaterialDataGpu::default()
        }];

        Ok(Self {
            blobs,
            bindless,
            arena,
            gbuf_pipe,
            ibl,
            particle_pipe,
            fx_pipe_hdr,
            particle_ssbo,
            particle_vbo,
            ribbon_vbo,
            sprite_pipe,
            wire_pipe,
            ui_atlas,
            ui_vbo,
            ui_ibo,
            wire_vbo,
            t,
            mesh_slices: BTreeMap::new(),
            tex_slots: BTreeMap::new(),
            tex_images: Vec::new(),
            mat_slots: BTreeMap::new(),
            mat_list,
            fallback_mesh_slice,
            fallback_mat_slot: 0,
            prev_view_proj: None,
            prev_models: BTreeMap::new(),
            frame_index: 0,
            burst_cursor: 0,
            extras: FullGraphicsFrameExtras::default(),
            font_atlas,
            white_uv,
        })
    }

    pub(crate) fn set_extras(&mut self, extras: FullGraphicsFrameExtras) {
        self.extras = extras;
    }

    pub(crate) fn register_mesh(
        &mut self,
        ctx: &VkContext,
        guid: AssetGuid,
        mesh: &CpuMeshData,
    ) -> Result<(), RenderError> {
        let slice = self.arena.append_mesh(ctx, mesh)?;
        self.mesh_slices.insert(guid, slice);
        Ok(())
    }

    pub(crate) fn register_texture(
        &mut self,
        ctx: &VkContext,
        guid: AssetGuid,
        texture: &CpuTextureData,
    ) -> Result<(), RenderError> {
        let gpu = GpuImage::upload_texture(ctx, texture)?;
        let slot = if let Some(&existing) = self.tex_slots.get(&guid) {
            self.bindless.update_texture_slot(ctx, existing, gpu.view);
            existing
        } else {
            let s = self.bindless.register_texture(ctx, gpu.view)?;
            self.tex_slots.insert(guid, s);
            s
        };
        self.tex_images.push(gpu);
        // Keep any materials referencing this guid synced.
        for (mat_idx, _, tex_opt) in self.mat_slots.values() {
            if *tex_opt == Some(guid)
                && let Some(m) = self.mat_list.get_mut(*mat_idx as usize)
            {
                m.textures_0[0] = slot;
            }
        }
        Ok(())
    }

    pub(crate) fn register_material(
        &mut self,
        guid: AssetGuid,
        params: MaterialParams,
        albedo_texture: Option<AssetGuid>,
    ) {
        let tex_slot = albedo_texture
            .and_then(|t| self.tex_slots.get(&t).copied())
            .unwrap_or(0);
        let gpu_mat = MaterialDataGpu {
            base_color_factor: params.base_color_factor,
            emissive_factor_intensity: [0.0, 0.0, 0.0, 0.0],
            pbr_shading: [
                params.roughness.clamp(0.04, 1.0),
                params.metallic.clamp(0.0, 1.0),
                params.ambient_strength,
                SHADING_DEFAULT_LIT,
            ],
            textures_0: [tex_slot, 1, 2, 0],
            ..MaterialDataGpu::default()
        };
        if let Some((slot, p_ref, t_ref)) = self.mat_slots.get_mut(&guid) {
            *p_ref = params;
            *t_ref = albedo_texture;
            if let Some(m) = self.mat_list.get_mut(*slot as usize) {
                *m = gpu_mat;
            }
        } else if self.mat_list.len() < MAX_MATERIALS {
            let slot = self.mat_list.len() as u32;
            self.mat_list.push(gpu_mat);
            self.mat_slots.insert(guid, (slot, params, albedo_texture));
        }
    }

    pub(crate) fn resize(
        &mut self,
        ctx: &VkContext,
        disp_w: u32,
        disp_h: u32,
    ) -> Result<(), RenderError> {
        let w = disp_w.max(64);
        let h = disp_h.max(64);
        if w == self.t.disp_w && h == self.t.disp_h {
            return Ok(());
        }
        ctx.wait_idle();
        let new_t = FullGraphicsTargets::create(ctx, w, h, &self.ibl, &self.blobs)?;
        let mut old_t = std::mem::replace(&mut self.t, new_t);
        old_t.destroy(&ctx.device);
        self.prev_view_proj = None;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_frame(
        &mut self,
        ctx: &VkContext,
        cmd: vk::CommandBuffer,
        profiler: &mut VkGpuProfiler,
        packet: &RenderFramePacket,
        output: FullGfxOutput,
    ) -> Result<(usize, u64), RenderError> {
        let (iw, ih) = (self.t.int_w, self.t.int_h);
        let aspect = (iw as f32) / (ih as f32);
        let (view, unjittered_vp) = compute_camera_relative_matrices(&packet.camera, Some(aspect));
        let jitter_ndc = halton_2_3_jitter_ndc(self.frame_index as u32, iw, ih);
        let mut jittered_vp = unjittered_vp;
        for c in 0..4 {
            jittered_vp[(0, c)] += jitter_ndc[0] * jittered_vp[(3, c)];
            jittered_vp[(1, c)] += jitter_ndc[1] * jittered_vp[(3, c)];
        }

        let vp_cols = mat4_to_cols(&jittered_vp);
        let prev_vp_cols = self.prev_view_proj.unwrap_or(vp_cols);
        self.prev_view_proj = Some(vp_cols);
        let inv_vp_cols = jittered_vp
            .try_inverse()
            .map(|m| mat4_to_cols(&m))
            .unwrap_or_else(|| mat4_to_cols(&nalgebra::Matrix4::identity()));
        let frustum_planes = extract_frustum_planes_lh_rev_z(&unjittered_vp);

        let sun = safe_normalize(&packet.environment.sun_direction);
        let moon = safe_normalize(&Vec3::new(-sun.x, (-sun.y).max(0.18), -sun.z));
        let cam_pos = packet.camera.position;
        let time_sec = self.extras.time_sec + (self.frame_index as f32) * (1.0 / 60.0);
        let tod = packet.environment.time_of_day_hours;
        let sky_blend_ratio = ((tod - 12.0).abs() / 12.0).clamp(0.0, 1.0);

        let frame_ubo = GlobalFrameUniform {
            view_proj_cam_rel: vp_cols,
            prev_view_proj_cam_rel: prev_vp_cols,
            view_cam_rel: mat4_to_cols(&view),
            sun_dir_intensity: [sun.x, sun.y, sun.z, packet.environment.sun_intensity],
            camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, time_sec],
            jitter_curr_prev: [jitter_ndc[0], jitter_ndc[1], 0.0, 0.0],
            wind_dir_strength: [0.82, 0.0, 0.56, 0.14],
            screen_size_inv: [iw as f32, ih as f32, 1.0 / iw as f32, 1.0 / ih as f32],
        };

        let (instances, triangle_count) = build_instance_list(
            &packet.opaque_draws,
            &self.mesh_slices,
            &self.mat_slots,
            &mut self.prev_models,
            self.fallback_mesh_slice,
            self.fallback_mat_slot,
            cam_pos,
            FULL_GFX_MAX_INSTANCES,
        );
        let draw_count = instances.len();
        let identity = mat4_to_cols(&nalgebra::Matrix4::identity());
        let bones: Vec<[[f32; 4]; 4]> = if packet.skin_matrices.is_empty() {
            vec![identity]
        } else {
            packet.skin_matrices.iter().copied().take(64).collect()
        };
        self.bindless.upload_frame_data(
            ctx,
            &frame_ubo,
            &instances,
            &self.mat_list,
            &bones,
            &bones,
        )?;

        // Decals & dynamic lights (default arena forge lights + runes when caller didn't override).
        let dev = &ctx.device;
        let decals = if self.extras.decals.is_empty() {
            default_arena_decals(cam_pos)
        } else {
            self.extras.decals.clone()
        };
        let lights = if self.extras.lights.is_empty() {
            default_forge_lights(cam_pos, time_sec)
        } else {
            self.extras.lights.clone()
        };
        let decal_count = decals.len().min(FULL_GFX_MAX_DECALS);
        let light_count = lights.len().min(FULL_GFX_MAX_LIGHTS);
        self.t
            .deferred
            .decal_cam_ubo
            .write_bytes(dev, as_pod_bytes(&inv_vp_cols))?;
        if decal_count > 0 {
            self.t
                .deferred
                .decal_ssbo
                .write_bytes(dev, as_pod_bytes(&decals[..decal_count]))?;
        }
        let gi_cam = GiCameraUbo {
            view_cam_rel: frame_ubo.view_cam_rel,
            inv_view_proj_cam_rel: inv_vp_cols,
            view_proj_cam_rel: vp_cols,
        };
        self.t
            .deferred
            .gi_cam_ubo
            .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&gi_cam)))?;
        let lit_ubo = DeferredLightingUniform {
            view_proj_cam_rel: vp_cols,
            inv_view_proj_cam_rel: inv_vp_cols,
            sun_dir_intensity: [
                sun.x,
                sun.y,
                sun.z,
                packet.environment.sun_intensity.max(1.35),
            ],
            sun_color_exposure: [1.0, 0.90, 0.74, 0.92],
            moon_dir_intensity: [moon.x, moon.y, moon.z, 0.35],
            moon_color_ibl: [0.46, 0.60, 0.95, 0.55],
            screen_size_inv: frame_ubo.screen_size_inv,
            gi_flags: [1.0, 0.85, 0.55, 1.8],
            light_count: light_count as u32,
            enable_contact_shadow: 1,
            debug_view: 0,
            pad: 0,
        };
        self.t
            .deferred
            .lit_ubo
            .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&lit_ubo)))?;
        if light_count > 0 {
            self.t
                .deferred
                .light_ssbo
                .write_bytes(dev, as_pod_bytes(&lights[..light_count]))?;
        }

        let sky_ubo = SkyCompositeUniform {
            inv_view_proj_cam_rel: inv_vp_cols,
            sun_dir_intensity: [
                sun.x,
                sun.y,
                sun.z,
                packet.environment.sun_intensity.max(1.35),
            ],
            moon_dir_intensity: [moon.x, moon.y, moon.z, 0.42],
            sky_params: [0.48, 0.88, time_sec, 1.0],
            screen_size_inv: frame_ubo.screen_size_inv,
            camera_params: [
                packet.camera.near.max(0.05),
                packet.camera.far.max(100.0),
                0.0025,
                0.76,
            ],
        };
        self.t
            .fx
            .sky_ubo
            .write_bytes(dev, as_pod_bytes(std::slice::from_ref(&sky_ubo)))?;

        if !self.extras.particle_bursts.is_empty() {
            let bursts = std::mem::take(&mut self.extras.particle_bursts);
            upload_particle_bursts(
                dev,
                &self.particle_ssbo,
                bursts,
                &mut self.burst_cursor,
                cam_pos,
            );
        }

        // Combine ambient golden aura ribbon with live `CosmeticWorld` weapon trail.
        let mut ribbon = build_aura_ribbon_verts(cam_pos, time_sec);
        ribbon.extend_from_slice(&self.extras.custom_ribbon_verts);
        let ribbon_count = ribbon.len().min(MAX_RIBBON_VERTS);
        if ribbon_count > 0 {
            self.ribbon_vbo
                .write_bytes(dev, as_pod_bytes(&ribbon[..ribbon_count]))?;
        }

        // Build native 1.0x UI + Korean `swash` HUD.
        let mut ui_idx_count = 0u32;
        let (verts, indices, new_tex) = rebuild_overlay_mesh(
            self.font_atlas.as_mut(),
            &mut self.white_uv,
            &self.extras.hud_title,
            &self.extras.hud_subline,
            &self.extras.extra_hud_labels,
            &packet.ui_primitives,
            &packet.sprites_2d,
        );
        if let Some(tex) = new_tex {
            let gpu = GpuImage::upload_texture(ctx, &tex)?;
            self.sprite_pipe.bind_atlas(dev, gpu.view);
            let mut old = std::mem::replace(&mut self.ui_atlas, gpu);
            old.destroy(dev);
        }
        let vc = verts.len().min(MAX_UI_VERTS);
        let ic = indices.len().min(MAX_UI_INDICES);
        if vc > 0 && ic > 0 {
            self.ui_vbo.write_bytes(dev, as_pod_bytes(&verts[..vc]))?;
            self.ui_ibo.write_bytes(dev, as_pod_bytes(&indices[..ic]))?;
            ui_idx_count = ic as u32;
        }
        let wire_count = self.extras.debug_wires.len().min(MAX_WIRE_VERTS);
        if wire_count > 0 {
            self.wire_vbo
                .write_bytes(dev, as_pod_bytes(&self.extras.debug_wires[..wire_count]))?;
        }

        // Derive camera right/up vectors from view matrix for particle billboards.
        let cam_right = [view.m11, view.m12, view.m13];
        let cam_up = [view.m21, view.m22, view.m23];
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
        let gi_cfg = default_all_enabled_gi_config();
        let postfx_cfg = default_all_enabled_postfx_config(sun_uv);

        let args = FullGfxRecordArgs {
            inst_count: draw_count as u32,
            decal_count: decal_count as u32,
            frustum_planes,
            near_plane: packet.camera.near.max(0.05),
            frame_index: self.frame_index as u32,
            sky_blend_ratio,
            sun_dir: [sun.x, sun.y, sun.z],
            moon_dir: [moon.x, moon.y, moon.z],
            time_sec,
            cam_right,
            cam_up,
            view_proj_cam_rel: vp_cols,
            particle_count: MAX_PARTICLES as u32,
            ribbon_vert_count: ribbon_count as u32,
            ui_idx_count,
            wire_vert_count: wire_count as u32,
            jitter_ndc,
            gi_cfg: &gi_cfg,
            postfx_cfg: &postfx_cfg,
        };
        record_full_gfx_frame(
            dev,
            cmd,
            profiler,
            &mut self.t,
            &self.bindless,
            &self.arena,
            &self.gbuf_pipe,
            &self.ibl,
            &self.particle_pipe,
            &self.fx_pipe_hdr,
            self.particle_vbo.buffer,
            self.ribbon_vbo.buffer,
            &self.sprite_pipe,
            &self.wire_pipe,
            self.ui_vbo.buffer,
            self.ui_ibo.buffer,
            self.wire_vbo.buffer,
            &args,
            output,
        );
        self.frame_index += 1;
        Ok((draw_count, triangle_count))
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
        self.sprite_pipe.destroy(dev);
        self.fx_pipe_hdr.destroy(dev);
        self.particle_pipe.destroy(dev);
        for img in &mut self.tex_images {
            img.destroy(dev);
        }
        self.tex_images.clear();
        self.t.destroy(dev);
        self.ibl.destroy(dev);
        self.gbuf_pipe.destroy(dev);
        self.arena.destroy(dev);
        self.bindless.destroy(dev);
    }
}
