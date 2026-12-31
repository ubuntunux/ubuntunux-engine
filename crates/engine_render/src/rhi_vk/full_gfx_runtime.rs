//! Unified real-time `StoneAge Ultra` Full Graphics Pipeline runtime owned by `VkRenderer`.

use crate::assets_skinned::CpuSkinnedMeshData;
use crate::procedural::build_procedural_box_mesh;
use crate::rhi::{CpuMeshData, CpuTextureData, MaterialParams, RenderError};
use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{
    GlobalBindlessTable, MaterialDataGpu, SHADING_DEFAULT_LIT, as_pod_bytes,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::full_gfx_config::{
    FullGraphicsFrameStats, FullGraphicsRuntimeConfig, SurfaceArchetype,
};
use crate::rhi_vk::full_gfx_defaults::MAX_PARTICLES;
use crate::rhi_vk::full_gfx_frame_prep::{
    FullGfxFxUi, prepare_camera_frame, upload_frame_uniforms, upload_overlays_and_fx,
};
use crate::rhi_vk::full_gfx_record::{FullGfxRecordArgs, record_full_gfx_frame};
use crate::rhi_vk::full_gfx_setup::{FULL_GFX_MAX_INSTANCES, FullGraphicsTargets};
use crate::rhi_vk::full_gfx_types::{
    FullGfxOutput, FullGraphicsFrameExtras, FullGraphicsShaderBlobs, gi_config_from_runtime,
    mat4_to_cols, postfx_config_from_runtime,
};
use crate::rhi_vk::full_gfx_upload::{RegisteredMatEntry, build_archetype_instances};
use crate::rhi_vk::gbuffer_targets::GBufferPipeline;
use crate::rhi_vk::ibl_probe_ultra::UltraIblProbe;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::shadow_pass::ShadowAtlasPass;
use crate::rhi_vk::skinned_arena::SkinnedGeometryArena;
use ash::vk;
use core_ids::AssetGuid;
use core_schema::RenderFramePacket;
use std::collections::BTreeMap;

const MAX_MATERIALS: usize = 256;
const MAX_BONES: usize = 256;

pub(crate) struct FullGraphicsRuntime {
    blobs: FullGraphicsShaderBlobs,
    config: FullGraphicsRuntimeConfig,
    last_stats: FullGraphicsFrameStats,
    bindless: GlobalBindlessTable,
    arena: GeometryArena,
    skinned_arena: SkinnedGeometryArena,
    shadow_indirect_buf: GpuBuffer,
    gbuf_pipes: [GBufferPipeline; SurfaceArchetype::GBUFFER_COUNT],
    shadow: ShadowAtlasPass,
    ibl: UltraIblProbe,
    fx_ui: FullGfxFxUi,
    t: FullGraphicsTargets,
    mesh_slices: BTreeMap<AssetGuid, MeshArenaSlice>,
    skinned_slices: BTreeMap<AssetGuid, MeshArenaSlice>,
    tex_slots: BTreeMap<AssetGuid, u32>,
    tex_images: Vec<GpuImage>,
    mat_slots: BTreeMap<AssetGuid, RegisteredMatEntry>,
    mat_list: Vec<MaterialDataGpu>,
    fallback_mesh_slice: MeshArenaSlice,
    fallback_mat_slot: u32,
    prev_view_proj: Option<[[f32; 4]; 4]>,
    prev_models: BTreeMap<u64, [[f32; 4]; 4]>,
    prev_bones: Vec<[[f32; 4]; 4]>,
    frame_index: u64,
    burst_cursor: usize,
    extras: FullGraphicsFrameExtras,
}

impl FullGraphicsRuntime {
    pub(crate) fn create(
        ctx: &VkContext,
        disp_w: u32,
        disp_h: u32,
        blobs: FullGraphicsShaderBlobs,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let config = FullGraphicsRuntimeConfig::ultra();
        let bindless =
            GlobalBindlessTable::create(ctx, FULL_GFX_MAX_INSTANCES, MAX_MATERIALS, MAX_BONES)?;
        let mut arena = GeometryArena::create(ctx, 524_288, 1_048_576)?;
        let skinned_arena = SkinnedGeometryArena::create(ctx, 131_072, 262_144)?;

        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let shadow_indirect_buf = GpuBuffer::create(
            ctx,
            (FULL_GFX_MAX_INSTANCES * std::mem::size_of::<vk::DrawIndexedIndirectCommand>()) as u64,
            vk::BufferUsageFlags::INDIRECT_BUFFER,
            host,
        )?;
        let gbuf_pipes = [
            GBufferPipeline::create_static_attrs(
                dev,
                bindless.set_layout,
                &blobs.gbuffer_standard,
                vk::CullModeFlags::BACK,
                3,
            )?,
            GBufferPipeline::create_skinned(dev, bindless.set_layout, &blobs.gbuffer_skinned)?,
            GBufferPipeline::create_static_attrs(
                dev,
                bindless.set_layout,
                &blobs.gbuffer_face,
                vk::CullModeFlags::BACK,
                3,
            )?,
            GBufferPipeline::create_static_attrs(
                dev,
                bindless.set_layout,
                &blobs.gbuffer_foliage,
                vk::CullModeFlags::NONE,
                3,
            )?,
            GBufferPipeline::create_static_attrs(
                dev,
                bindless.set_layout,
                &blobs.gbuffer_landscape,
                vk::CullModeFlags::BACK,
                4,
            )?,
            GBufferPipeline::create_static_attrs(
                dev,
                bindless.set_layout,
                &blobs.gbuffer_triplanar,
                vk::CullModeFlags::BACK,
                2,
            )?,
        ];
        let shadow = ShadowAtlasPass::create(
            ctx,
            bindless.set_layout,
            &blobs.shadow_depth,
            &blobs.shadow_depth_skinned,
        )?;
        let ibl = UltraIblProbe::create(
            ctx,
            &blobs.sky_cubemap_gen_spv,
            &blobs.convolve_cube_spv,
            &blobs.prefilter_cube_spv,
            &blobs.brdf_lut_spv,
        )?;
        let mut t = FullGraphicsTargets::create(
            ctx,
            disp_w,
            disp_h,
            config.render_scale,
            bindless.set_layout,
            bindless.instance_ssbo.buffer,
            &shadow,
            &ibl,
            &blobs,
        )?;
        t.ultra.select_lut(dev, &t.fx, config.lut_preset);
        let fx_ui = FullGfxFxUi::create(ctx, &blobs)?;

        let fallback_mesh_slice =
            arena.append_mesh(ctx, &build_procedural_box_mesh([0.5, 0.5, 0.5], 0.5))?;
        let mat_list = vec![MaterialDataGpu {
            base_color_factor: [0.85, 0.85, 0.9, 1.0],
            pbr_shading: [0.55, 0.1, 1.0, SHADING_DEFAULT_LIT],
            ..MaterialDataGpu::default()
        }];

        Ok(Self {
            blobs,
            config,
            last_stats: FullGraphicsFrameStats::default(),
            bindless,
            arena,
            skinned_arena,
            shadow_indirect_buf,
            gbuf_pipes,
            shadow,
            ibl,
            fx_ui,
            t,
            mesh_slices: BTreeMap::new(),
            skinned_slices: BTreeMap::new(),
            tex_slots: BTreeMap::new(),
            tex_images: Vec::new(),
            mat_slots: BTreeMap::new(),
            mat_list,
            fallback_mesh_slice,
            fallback_mat_slot: 0,
            prev_view_proj: None,
            prev_models: BTreeMap::new(),
            prev_bones: Vec::new(),
            frame_index: 0,
            burst_cursor: 0,
            extras: FullGraphicsFrameExtras::default(),
        })
    }

    pub(crate) fn config(&self) -> &FullGraphicsRuntimeConfig {
        &self.config
    }

    pub(crate) fn stats(&self) -> FullGraphicsFrameStats {
        self.last_stats.clone()
    }

    pub(crate) fn set_config(
        &mut self,
        ctx: &VkContext,
        cfg: FullGraphicsRuntimeConfig,
    ) -> Result<(), RenderError> {
        let scale_changed = (cfg.render_scale - self.config.render_scale).abs() > 0.01;
        let lut_changed = cfg.lut_preset != self.config.lut_preset;
        self.config = cfg;
        if scale_changed {
            let (dw, dh) = (self.t.disp_w, self.t.disp_h);
            ctx.wait_idle();
            let new_t = FullGraphicsTargets::create(
                ctx,
                dw,
                dh,
                self.config.render_scale,
                self.bindless.set_layout,
                self.bindless.instance_ssbo.buffer,
                &self.shadow,
                &self.ibl,
                &self.blobs,
            )?;
            let mut old_t = std::mem::replace(&mut self.t, new_t);
            old_t.destroy(&ctx.device);
            self.prev_view_proj = None;
            self.frame_index = 0;
        }
        if lut_changed || scale_changed {
            self.t
                .ultra
                .select_lut(&ctx.device, &self.t.fx, self.config.lut_preset);
        }
        Ok(())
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

    pub(crate) fn register_skinned_mesh(
        &mut self,
        ctx: &VkContext,
        guid: AssetGuid,
        mesh: &CpuSkinnedMeshData,
    ) -> Result<(), RenderError> {
        let slice = self.skinned_arena.append_mesh(ctx, mesh)?;
        self.skinned_slices.insert(guid, slice);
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
        crate::rhi_vk::full_gfx_upload::rebind_material_texture_slot(
            &self.mat_slots,
            &mut self.mat_list,
            guid,
            slot,
        );
        Ok(())
    }

    pub(crate) fn register_material(
        &mut self,
        guid: AssetGuid,
        params: MaterialParams,
        albedo_tex: Option<AssetGuid>,
    ) {
        let tex_slot = albedo_tex
            .and_then(|t| self.tex_slots.get(&t).copied())
            .unwrap_or(0);
        let gpu_mat = MaterialDataGpu {
            base_color_factor: params.base_color_factor,
            pbr_shading: [
                params.roughness.clamp(0.04, 1.0),
                params.metallic.clamp(0.0, 1.0),
                params.ambient_strength,
                SHADING_DEFAULT_LIT,
            ],
            textures_0: [tex_slot, 1, 2, 0],
            ..MaterialDataGpu::default()
        };
        self.register_material_ex(guid, gpu_mat, SurfaceArchetype::Standard, albedo_tex);
    }

    pub(crate) fn register_material_ex(
        &mut self,
        guid: AssetGuid,
        gpu_mat: MaterialDataGpu,
        archetype: SurfaceArchetype,
        albedo_tex: Option<AssetGuid>,
    ) {
        self.register_material_instance(
            guid,
            gpu_mat,
            archetype,
            [albedo_tex, None, None, None],
            [None; 4],
        );
    }

    pub(crate) fn register_material_instance(
        &mut self,
        guid: AssetGuid,
        gpu_mat: MaterialDataGpu,
        archetype: SurfaceArchetype,
        tex_slots_0: [Option<AssetGuid>; 4],
        tex_slots_1: [Option<AssetGuid>; 4],
    ) {
        crate::rhi_vk::full_gfx_upload::insert_material_instance(
            &mut self.mat_slots,
            &mut self.mat_list,
            &self.tex_slots,
            guid,
            gpu_mat,
            archetype,
            tex_slots_0,
            tex_slots_1,
            MAX_MATERIALS,
        );
    }

    pub(crate) fn load_stoneage_environment_textures(
        &mut self,
        ctx: &VkContext,
        vfs: &dyn core_schema::VirtualAssetIo,
    ) -> Result<usize, RenderError> {
        crate::rhi_vk::full_gfx_celestial::upload_celestial_and_atmo_dds(
            &mut self.t.ultra,
            ctx,
            vfs,
        )
    }

    pub(crate) fn resolve_texture_slot(&self, guid: AssetGuid) -> u32 {
        self.tex_slots.get(&guid).copied().unwrap_or(0)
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
        let new_t = FullGraphicsTargets::create(
            ctx,
            w,
            h,
            self.config.render_scale,
            self.bindless.set_layout,
            self.bindless.instance_ssbo.buffer,
            &self.shadow,
            &self.ibl,
            &self.blobs,
        )?;
        let mut old_t = std::mem::replace(&mut self.t, new_t);
        old_t.destroy(&ctx.device);
        self.t
            .ultra
            .select_lut(&ctx.device, &self.t.fx, self.config.lut_preset);
        self.prev_view_proj = None;
        self.frame_index = 0;
        Ok(())
    }

    pub(crate) fn record_frame(
        &mut self,
        ctx: &VkContext,
        cmd: vk::CommandBuffer,
        profiler: &mut VkGpuProfiler,
        packet: &RenderFramePacket,
        output: FullGfxOutput,
    ) -> Result<(usize, u64), RenderError> {
        let dev = &ctx.device;
        let (iw, ih) = (self.t.int_w, self.t.int_h);
        let cam_pos = packet.camera.position;
        let time_sec = self.extras.time_sec + (self.frame_index as f32) * (1.0 / 60.0);
        let cp = prepare_camera_frame(
            packet,
            &self.config,
            &mut self.prev_view_proj,
            iw,
            ih,
            self.frame_index,
            time_sec,
        );

        let bucketed = build_archetype_instances(
            &packet.opaque_draws,
            &self.mesh_slices,
            &self.skinned_slices,
            &self.mat_slots,
            &mut self.prev_models,
            self.fallback_mesh_slice,
            self.fallback_mat_slot,
            cam_pos,
            FULL_GFX_MAX_INSTANCES,
        );
        let draw_count = bucketed.instances.len();
        if draw_count > 0 {
            self.shadow_indirect_buf
                .write_bytes(dev, as_pod_bytes(&bucketed.indirect_cmds))?;
        }

        let identity = mat4_to_cols(&nalgebra::Matrix4::identity());
        let bones: Vec<[[f32; 4]; 4]> = if packet.skin_matrices.is_empty() {
            vec![identity]
        } else {
            packet
                .skin_matrices
                .iter()
                .copied()
                .take(MAX_BONES)
                .collect()
        };
        let prev_bones = if self.prev_bones.len() == bones.len() {
            &self.prev_bones
        } else {
            &bones
        };
        self.bindless.upload_frame_data(
            ctx,
            &cp.frame_ubo,
            &bucketed.instances,
            &self.mat_list,
            &bones,
            prev_bones,
        )?;
        self.prev_bones = bones;

        let prep = upload_frame_uniforms(
            dev,
            &self.t,
            &self.shadow,
            &self.config,
            &self.extras,
            packet,
            &cp.frame_ubo,
            cp.vp_cols,
            cp.prev_vp_cols,
            cp.inv_vp_cols,
            cp.inv_proj_cols,
            cp.frustum_planes,
            cp.sun,
            cp.moon,
            cam_pos,
            time_sec,
            self.frame_index,
        )?;
        let ov = upload_overlays_and_fx(
            ctx,
            &mut self.extras,
            packet,
            &self.fx_ui.particle_ssbo,
            &mut self.burst_cursor,
            &self.fx_ui.ribbon_vbo,
            &mut self.fx_ui.font_atlas,
            &mut self.fx_ui.white_uv,
            &self.fx_ui.sprite_pipe,
            &mut self.fx_ui.ui_atlas,
            &self.fx_ui.ui_vbo,
            &self.fx_ui.ui_ibo,
            &self.fx_ui.wire_vbo,
            cam_pos,
            time_sec,
        )?;

        let gi_cfg = gi_config_from_runtime(&self.config);
        let fx = &self.fx_ui;
        let _ = fx
            .ui_comp_pipe
            .upload_quads(dev, &self.extras.styled_ui_quads)?;
        let postfx_cfg = postfx_config_from_runtime(&self.config, cp.sun_uv);
        let args = FullGfxRecordArgs {
            inst_count: draw_count as u32,
            gbuffer_buckets: bucketed.gbuffer_buckets,
            water_range: bucketed.water_range,
            translucent_range: bucketed.translucent_range,
            decal_count: prep.decal_count,
            frame_index: self.frame_index as u32,
            sun_dir: [cp.sun.x, cp.sun.y, cp.sun.z],
            sun_intensity: packet.environment.sun_intensity.max(1.35),
            moon_dir: [cp.moon.x, cp.moon.y, cp.moon.z],
            time_sec,
            cam_right: [cp.view.m11, cp.view.m12, cp.view.m13],
            cam_up: [cp.view.m21, cp.view.m22, cp.view.m23],
            view_proj_cam_rel: cp.vp_cols,
            particle_count: MAX_PARTICLES as u32,
            ribbon_vert_count: ov.ribbon_count,
            ui_idx_count: ov.ui_idx_count,
            wire_vert_count: ov.wire_count,
            styled_ui_quads: &self.extras.styled_ui_quads,
            jitter_ndc: cp.jitter_ndc,
            gi_cfg: &gi_cfg,
            postfx_cfg: &postfx_cfg,
            runtime_cfg: &self.config,
            shadow_uniform: &prep.shadow_uniform,
            env_celestial: crate::rhi_vk::full_gfx_celestial::build_celestial_env_pc(
                &packet.environment,
                &self.config,
            ),
        };
        record_full_gfx_frame(
            dev,
            cmd,
            profiler,
            &mut self.t,
            &self.bindless,
            &self.arena,
            &self.skinned_arena,
            self.shadow_indirect_buf.buffer,
            &self.gbuf_pipes,
            &self.shadow,
            &mut self.ibl,
            &self.fx_ui.particle_pipe,
            &self.fx_ui.fx_pipe_hdr,
            self.fx_ui.particle_vbo.buffer,
            self.fx_ui.ribbon_vbo.buffer,
            &self.fx_ui.sprite_pipe,
            &self.fx_ui.ui_comp_pipe,
            &self.fx_ui.wire_pipe,
            self.fx_ui.ui_vbo.buffer,
            self.fx_ui.ui_ibo.buffer,
            self.fx_ui.wire_vbo.buffer,
            &args,
            output,
        );

        let snap = if self.frame_index > 0 {
            self.t.culler.read_counter_snapshot(dev)
        } else {
            Default::default()
        };
        let arch_counts = std::array::from_fn(|i| bucketed.gbuffer_buckets[i].1);
        self.last_stats = FullGraphicsFrameStats {
            internal_extent: [iw, ih],
            display_extent: [self.t.disp_w, self.t.disp_h],
            render_scale: self.config.render_scale,
            total_instances: draw_count as u32,
            visible_instances: snap.visible_count,
            hiz_culled_instances: snap.culled_count,
            pass2_recovered_instances: snap.pass2_recovered,
            water_draws: bucketed.water_range.1,
            translucent_draws: bucketed.translucent_range.1,
            archetype_counts: arch_counts,
            total_gpu_ms: self.last_stats.total_gpu_ms,
        };
        self.frame_index += 1;
        Ok((draw_count, bucketed.triangle_count))
    }

    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        self.shadow_indirect_buf.destroy(dev);
        self.fx_ui.destroy(dev);
        for img in &mut self.tex_images {
            img.destroy(dev);
        }
        self.tex_images.clear();
        self.t.destroy(dev);
        self.ibl.destroy(dev);
        self.shadow.destroy(dev);
        for p in &mut self.gbuf_pipes {
            p.destroy(dev);
        }
        self.skinned_arena.destroy(dev);
        self.arena.destroy(dev);
        self.bindless.destroy(dev);
    }
}
