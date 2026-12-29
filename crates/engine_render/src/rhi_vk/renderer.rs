use crate::passes::{AovInspectConfig, AovTargetInfo};
use crate::procedural::{build_procedural_box_mesh, build_solid_rgba_texture};
use crate::render_graph::DualResolutionConfig;
use crate::rg_executor::RgFrameExecutionStats;
use crate::rhi::{
    CpuMeshData, CpuTextureData, MaterialParams, RenderError, RendererConfig, ShaderBinaryPair,
};
use crate::rhi_vk::allocator::{DEFAULT_UPLOAD_BUDGET_BYTES, L1VramPool};
use crate::rhi_vk::aov_pass::AovInspectorPipeline;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::pipeline::StaticPbrPipeline;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage, GpuMesh, OffscreenTargets};
use crate::rhi_vk::rg_backend::VkRenderGraphRuntime;
use crate::rhi_vk::swapchain::VkSwapchain;
use crate::rhi_vk::transfer::TransferBenchResult;
use ash::vk;
use core_ids::AssetGuid;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use std::collections::BTreeMap;

const MAX_MATERIAL_SETS: u32 = 128;

pub(crate) struct RegisteredMaterial {
    pub(crate) params: MaterialParams,
    pub(crate) texture: Option<AssetGuid>,
    pub(crate) descriptor_set: vk::DescriptorSet,
}

/// Vulkan 1.3 renderer supporting both swapchain-less headless offscreen capture
/// and windowed swapchain presentation through a single executable `RenderGraph`
/// (`DynamicRendering` + `Synchronization2` + dual-resolution + live AOV inspector).
pub struct VkRenderer {
    pub(crate) ctx: VkContext,
    pub(crate) vram_pool: L1VramPool,
    pub(crate) profiler: VkGpuProfiler,
    pub(crate) pipeline: StaticPbrPipeline,
    pub(crate) postfx: Option<crate::rhi_vk::postfx::LookDevPostFxPipeline>,
    pub(crate) aov_pass: Option<AovInspectorPipeline>,
    pub(crate) aov_config: AovInspectConfig,
    pub(crate) rg_runtime: VkRenderGraphRuntime,
    pub(crate) full_gfx: Option<crate::rhi_vk::full_gfx_runtime::FullGraphicsRuntime>,
    pub(crate) dual_res: DualResolutionConfig,
    pub(crate) last_rg_stats: RgFrameExecutionStats,
    pub(crate) camera_ubo: GpuBuffer,
    pub(crate) offscreen: OffscreenTargets,
    pub(crate) swapchain: Option<VkSwapchain>,
    pub(crate) fallback_mesh: GpuMesh,
    pub(crate) fallback_texture: GpuImage,
    pub(crate) fallback_set: vk::DescriptorSet,
    pub(crate) meshes: BTreeMap<AssetGuid, GpuMesh>,
    pub(crate) textures: BTreeMap<AssetGuid, GpuImage>,
    pub(crate) materials: BTreeMap<AssetGuid, RegisteredMaterial>,
    pub(crate) clear_color: [f32; 4],
    pub(crate) color_format: vk::Format,
    shut_down: bool,
}

impl VkRenderer {
    pub fn new_headless(
        config: &RendererConfig,
        shaders: &ShaderBinaryPair,
    ) -> Result<Self, RenderError> {
        let ctx = VkContext::new(
            &config.app_name,
            config.enable_validation,
            config.prefer_discrete_gpu,
            &[],
            false,
        )?;
        Self::finish_init(ctx, config, shaders, None, vk::Format::R8G8B8A8_SRGB)
    }

    #[allow(unsafe_code)]
    pub fn new_for_window(
        config: &RendererConfig,
        shaders: &ShaderBinaryPair,
        display_handle: RawDisplayHandle,
        window_handle: RawWindowHandle,
    ) -> Result<Self, RenderError> {
        let surface_exts = ash_window::enumerate_required_extensions(display_handle)
            .map_err(|err| RenderError::Vulkan(format!("surface extension query failed: {err}")))?;
        let ctx = VkContext::new(
            &config.app_name,
            config.enable_validation,
            config.prefer_discrete_gpu,
            surface_exts,
            true,
        )?;
        let swapchain = VkSwapchain::create(
            &ctx,
            display_handle,
            window_handle,
            config.width,
            config.height,
        )?;
        let color_fmt = swapchain.format;
        Self::finish_init(ctx, config, shaders, Some(swapchain), color_fmt)
    }

    fn finish_init(
        ctx: VkContext,
        config: &RendererConfig,
        shaders: &ShaderBinaryPair,
        swapchain: Option<VkSwapchain>,
        pipeline_color_format: vk::Format,
    ) -> Result<Self, RenderError> {
        let vram_pool = L1VramPool::new(&ctx, DEFAULT_UPLOAD_BUDGET_BYTES)?;
        let profiler = VkGpuProfiler::new(
            &ctx.device,
            ctx.timestamp_period_ns,
            ctx.timestamp_valid_bits,
            16,
        );
        let pipeline = StaticPbrPipeline::create(
            &ctx.device,
            shaders,
            pipeline_color_format,
            vk::Format::D32_SFLOAT,
            MAX_MATERIAL_SETS,
        )?;
        let camera_ubo = GpuBuffer::create(
            &ctx,
            std::mem::size_of::<crate::rhi_vk::pipeline::CameraUniformData>() as vk::DeviceSize,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let (disp_w, disp_h) = if let Some(sc) = swapchain.as_ref() {
            (sc.extent.width.max(1), sc.extent.height.max(1))
        } else {
            (config.width.max(1), config.height.max(1))
        };
        let offscreen = OffscreenTargets::create(&ctx, config.width.max(1), config.height.max(1))?;
        let fallback_mesh =
            GpuMesh::upload(&ctx, &build_procedural_box_mesh([0.5, 0.5, 0.5], 0.5))?;
        let fallback_texture =
            GpuImage::upload_texture(&ctx, &build_solid_rgba_texture([210, 210, 215, 255]))?;
        let fallback_set = pipeline.allocate_and_write_set(
            &ctx.device,
            camera_ubo.buffer,
            fallback_texture.view,
        )?;

        Ok(Self {
            ctx,
            vram_pool,
            profiler,
            pipeline,
            postfx: None,
            aov_pass: None,
            aov_config: AovInspectConfig::default(),
            rg_runtime: VkRenderGraphRuntime::default(),
            full_gfx: None,
            dual_res: DualResolutionConfig::new(disp_w, disp_h, 1.0),
            last_rg_stats: RgFrameExecutionStats::default(),
            camera_ubo,
            offscreen,
            swapchain,
            fallback_mesh,
            fallback_texture,
            fallback_set,
            meshes: BTreeMap::new(),
            textures: BTreeMap::new(),
            materials: BTreeMap::new(),
            clear_color: config.clear_color,
            color_format: pipeline_color_format,
            shut_down: false,
        })
    }

    pub fn device_name(&self) -> &str {
        &self.ctx.device_name
    }

    pub fn validation_counts(&self) -> (u32, u32) {
        self.ctx.validation_counts()
    }

    pub fn dual_resolution(&self) -> DualResolutionConfig {
        self.dual_res
    }

    pub fn last_render_graph_stats(&self) -> &RgFrameExecutionStats {
        &self.last_rg_stats
    }

    /// Sets internal 3D render scale (`0.5..=1.0`) and updates the negative mip-LOD bias sampler.
    pub fn set_render_scale(&mut self, render_scale: f32) -> Result<(), RenderError> {
        let (dw, dh) = self.dual_res.display_extent();
        self.dual_res = DualResolutionConfig::new(dw, dh, render_scale);
        let bias = self.dual_res.mip_lod_bias();
        self.ctx.wait_idle();
        if self.pipeline.set_mip_lod_bias(&self.ctx.device, bias)? {
            self.rebind_all_material_sets()?;
        }
        Ok(())
    }

    /// Resizes offscreen display targets while preserving the current `render_scale`.
    pub fn resize_offscreen(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        let w = width.max(1);
        let h = height.max(1);
        self.ctx.wait_idle();
        self.offscreen.destroy(&self.ctx.device);
        self.offscreen = OffscreenTargets::create(&self.ctx, w, h)?;
        self.dual_res = DualResolutionConfig::new(w, h, self.dual_res.render_scale);
        if let Some(aov) = self.aov_pass.as_mut() {
            aov.resize_output(&self.ctx, w, h)?;
        }
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.resize(&self.ctx, w, h)?;
        }
        Ok(())
    }

    /// Attaches the live RenderGraph AOV Inspector compute pipeline (`aov_inspector.comp`).
    pub fn attach_aov_inspector(
        &mut self,
        comp_spirv: &[u32],
        entry: &str,
    ) -> Result<(), RenderError> {
        let (dw, dh) = self.dual_res.display_extent();
        let new_aov = AovInspectorPipeline::create(&self.ctx, dw, dh, comp_spirv, entry)?;
        self.ctx.wait_idle();
        if let Some(mut old) = self.aov_pass.replace(new_aov) {
            old.destroy(&self.ctx.device);
        }
        Ok(())
    }

    /// Attaches the unified real-time full-graphics pipeline (Phase 7-B ~ 9-B)
    /// so all modern graphics features run live in both windowed and headless modes.
    pub fn attach_full_graphics_pipeline(
        &mut self,
        blobs: crate::rhi_vk::FullGraphicsShaderBlobs,
    ) -> Result<(), RenderError> {
        let (dw, dh) = self.dual_res.display_extent();
        let fg =
            crate::rhi_vk::full_gfx_runtime::FullGraphicsRuntime::create(&self.ctx, dw, dh, blobs)?;
        self.ctx.wait_idle();
        if let Some(mut old) = self.full_gfx.replace(fg) {
            old.destroy(&self.ctx.device);
        }
        Ok(())
    }

    pub fn has_full_graphics_pipeline(&self) -> bool {
        self.full_gfx.is_some()
    }

    pub fn set_full_graphics_extras(&mut self, extras: crate::rhi_vk::FullGraphicsFrameExtras) {
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.set_extras(extras);
        }
    }

    pub fn set_full_graphics_config(
        &mut self,
        cfg: crate::rhi_vk::FullGraphicsRuntimeConfig,
    ) -> Result<(), RenderError> {
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.set_config(&self.ctx, cfg)?;
        }
        Ok(())
    }

    pub fn full_graphics_config(&self) -> Option<crate::rhi_vk::FullGraphicsRuntimeConfig> {
        self.full_gfx.as_ref().map(|fg| fg.config().clone())
    }

    pub fn full_graphics_stats(&self) -> crate::rhi_vk::FullGraphicsFrameStats {
        self.full_gfx
            .as_ref()
            .map(|fg| fg.stats())
            .unwrap_or_default()
    }

    pub fn register_skinned_mesh(
        &mut self,
        guid: AssetGuid,
        mesh: &crate::assets_skinned::CpuSkinnedMeshData,
    ) -> Result<(), RenderError> {
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.register_skinned_mesh(&self.ctx, guid, mesh)?;
        }
        Ok(())
    }

    pub fn register_material_ex(
        &mut self,
        guid: AssetGuid,
        gpu_mat: crate::rhi_vk::MaterialDataGpu,
        archetype: crate::rhi_vk::SurfaceArchetype,
        albedo_texture: Option<AssetGuid>,
    ) {
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.register_material_ex(guid, gpu_mat, archetype, albedo_texture);
        }
    }

    pub fn resolve_bindless_texture_slot(&self, guid: AssetGuid) -> u32 {
        self.full_gfx
            .as_ref()
            .map(|fg| fg.resolve_texture_slot(guid))
            .unwrap_or(0)
    }

    pub fn register_aov_demo_targets(&mut self) -> Result<(), RenderError> {
        let Some(aov) = self.aov_pass.as_mut() else {
            return Err(RenderError::Vulkan("AOV inspector not attached".to_owned()));
        };
        aov.register_demo_targets(&self.ctx)
    }

    pub fn set_aov_inspect_config(&mut self, cfg: AovInspectConfig) {
        self.aov_config = cfg;
    }

    pub fn list_aov_targets(&self) -> Vec<AovTargetInfo> {
        let (iw, ih) = self.dual_res.internal_extent();
        if let Some(aov) = self.aov_pass.as_ref() {
            aov.list_targets(iw, ih)
        } else {
            vec![AovTargetInfo {
                name: "internal_color".to_owned(),
                view_type: crate::passes::AovViewType::Texture2D,
                width: iw,
                height: ih,
                depth_or_layers: 1,
                mip_levels: 1,
            }]
        }
    }

    pub fn benchmark_async_transfer(
        &self,
        payload_bytes: usize,
    ) -> Result<TransferBenchResult, RenderError> {
        self.ctx.benchmark_async_transfer(payload_bytes)
    }

    fn rebind_all_material_sets(&mut self) -> Result<(), RenderError> {
        self.fallback_set = self.pipeline.allocate_and_write_set(
            &self.ctx.device,
            self.camera_ubo.buffer,
            self.fallback_texture.view,
        )?;
        let mat_entries: Vec<(AssetGuid, Option<AssetGuid>)> = self
            .materials
            .iter()
            .map(|(k, m)| (*k, m.texture))
            .collect();
        for (key, tex_opt) in mat_entries {
            let view = tex_opt
                .and_then(|t| self.textures.get(&t))
                .map(|img| img.view)
                .unwrap_or(self.fallback_texture.view);
            let new_set = self.pipeline.allocate_and_write_set(
                &self.ctx.device,
                self.camera_ubo.buffer,
                view,
            )?;
            if let Some(mat) = self.materials.get_mut(&key) {
                mat.descriptor_set = new_set;
            }
        }
        Ok(())
    }

    pub fn register_mesh(
        &mut self,
        guid: AssetGuid,
        mesh: &CpuMeshData,
    ) -> Result<(), RenderError> {
        let gpu = GpuMesh::upload(&self.ctx, mesh)?;
        if let Some(mut old) = self.meshes.insert(guid, gpu) {
            self.ctx.wait_idle();
            old.destroy(&self.ctx.device);
        }
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.register_mesh(&self.ctx, guid, mesh)?;
        }
        Ok(())
    }

    pub fn register_texture(
        &mut self,
        guid: AssetGuid,
        texture: &CpuTextureData,
    ) -> Result<(), RenderError> {
        let gpu = GpuImage::upload_texture(&self.ctx, texture)?;
        if let Some(mut old) = self.textures.insert(guid, gpu) {
            self.ctx.wait_idle();
            old.destroy(&self.ctx.device);
        }
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.register_texture(&self.ctx, guid, texture)?;
        }
        Ok(())
    }

    /// Hot-reloads a texture in place and rebinds every material descriptor set referencing it.
    pub fn update_texture_and_rebind(
        &mut self,
        guid: AssetGuid,
        texture: &CpuTextureData,
    ) -> Result<usize, RenderError> {
        let gpu = GpuImage::upload_texture(&self.ctx, texture)?;
        let new_view = gpu.view;
        self.ctx.wait_idle();
        if let Some(mut old) = self.textures.insert(guid, gpu) {
            old.destroy(&self.ctx.device);
        }

        let mut rebound = 0usize;
        let mat_keys: Vec<AssetGuid> = self
            .materials
            .iter()
            .filter(|(_, m)| m.texture == Some(guid))
            .map(|(k, _)| *k)
            .collect();
        for key in mat_keys {
            let new_set = self.pipeline.allocate_and_write_set(
                &self.ctx.device,
                self.camera_ubo.buffer,
                new_view,
            )?;
            if let Some(mat) = self.materials.get_mut(&key) {
                mat.descriptor_set = new_set;
                rebound += 1;
            }
        }
        if let Some(fg) = self.full_gfx.as_mut() {
            let _ = fg.register_texture(&self.ctx, guid, texture);
        }
        Ok(rebound)
    }

    /// Hot-reloads SPIR-V shader binaries, rebuilding the graphics pipeline and material sets.
    pub fn reload_shaders(&mut self, shaders: &ShaderBinaryPair) -> Result<(), RenderError> {
        let mut new_pipeline = StaticPbrPipeline::create(
            &self.ctx.device,
            shaders,
            self.color_format,
            vk::Format::D32_SFLOAT,
            MAX_MATERIAL_SETS,
        )?;
        let _ = new_pipeline.set_mip_lod_bias(&self.ctx.device, self.dual_res.mip_lod_bias())?;
        self.ctx.wait_idle();
        let new_fallback_set = new_pipeline.allocate_and_write_set(
            &self.ctx.device,
            self.camera_ubo.buffer,
            self.fallback_texture.view,
        )?;
        let mut new_sets = Vec::with_capacity(self.materials.len());
        for (guid, mat) in &self.materials {
            let view = mat
                .texture
                .and_then(|t| self.textures.get(&t))
                .map(|img| img.view)
                .unwrap_or(self.fallback_texture.view);
            let set = new_pipeline.allocate_and_write_set(
                &self.ctx.device,
                self.camera_ubo.buffer,
                view,
            )?;
            new_sets.push((*guid, set));
        }

        let mut old_pipeline = std::mem::replace(&mut self.pipeline, new_pipeline);
        self.fallback_set = new_fallback_set;
        for (guid, set) in new_sets {
            if let Some(mat) = self.materials.get_mut(&guid) {
                mat.descriptor_set = set;
            }
        }
        old_pipeline.destroy(&self.ctx.device);
        Ok(())
    }

    pub fn register_material(
        &mut self,
        guid: AssetGuid,
        params: MaterialParams,
        albedo_texture: Option<AssetGuid>,
    ) -> Result<(), RenderError> {
        let view = albedo_texture
            .and_then(|tex_id| self.textures.get(&tex_id))
            .map(|img| img.view)
            .unwrap_or(self.fallback_texture.view);
        let descriptor_set =
            self.pipeline
                .allocate_and_write_set(&self.ctx.device, self.camera_ubo.buffer, view)?;
        self.materials.insert(
            guid,
            RegisteredMaterial {
                params,
                texture: albedo_texture,
                descriptor_set,
            },
        );
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.register_material(guid, params, albedo_texture);
        }
        Ok(())
    }

    pub fn resize_window(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        let Some(sc) = self.swapchain.as_mut() else {
            return Err(RenderError::NoSwapchain);
        };
        sc.recreate(&self.ctx, width, height)?;
        let (w, h) = (sc.extent.width.max(1), sc.extent.height.max(1));
        self.dual_res = DualResolutionConfig::new(w, h, self.dual_res.render_scale);
        if let Some(aov) = self.aov_pass.as_mut() {
            aov.resize_output(&self.ctx, w, h)?;
        }
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.resize(&self.ctx, w, h)?;
        }
        Ok(())
    }

    /// Idempotent GPU teardown executed strictly in reverse creation order.
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.ctx.wait_idle();

        self.rg_runtime
            .destroy(&self.ctx.device, &mut self.vram_pool);
        if let Some(mut fg) = self.full_gfx.take() {
            fg.destroy(&self.ctx.device);
        }
        if let Some(mut aov) = self.aov_pass.take() {
            aov.destroy(&self.ctx.device);
        }
        if let Some(mut pf) = self.postfx.take() {
            pf.destroy(&self.ctx.device);
        }
        for mut mesh in std::mem::take(&mut self.meshes).into_values() {
            mesh.destroy(&self.ctx.device);
        }
        for mut tex in std::mem::take(&mut self.textures).into_values() {
            tex.destroy(&self.ctx.device);
        }
        self.materials.clear();
        self.fallback_mesh.destroy(&self.ctx.device);
        self.fallback_texture.destroy(&self.ctx.device);
        self.offscreen.destroy(&self.ctx.device);
        self.camera_ubo.destroy(&self.ctx.device);
        self.pipeline.destroy(&self.ctx.device);
        self.profiler.destroy(&self.ctx.device);
        if let Some(mut sc) = self.swapchain.take() {
            sc.destroy(&self.ctx);
        }
        self.vram_pool.shutdown(&self.ctx.device);
        self.ctx.destroy();
    }
}

impl Drop for VkRenderer {
    fn drop(&mut self) {
        self.shutdown();
    }
}
