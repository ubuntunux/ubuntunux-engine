use crate::procedural::{build_procedural_box_mesh, build_solid_rgba_texture};
use crate::rhi::{
    CpuMeshData, CpuTextureData, MaterialParams, RenderError, RendererConfig, ShaderBinaryPair,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::pipeline::StaticPbrPipeline;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage, GpuMesh, OffscreenTargets};
use crate::rhi_vk::swapchain::VkSwapchain;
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
/// and windowed swapchain presentation (`DynamicRendering` + `Synchronization2`).
pub struct VkRenderer {
    pub(crate) ctx: VkContext,
    pub(crate) profiler: VkGpuProfiler,
    pub(crate) pipeline: StaticPbrPipeline,
    pub(crate) postfx: Option<crate::rhi_vk::postfx::LookDevPostFxPipeline>,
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
            profiler,
            pipeline,
            postfx: None,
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
        Ok(rebound)
    }

    /// Hot-reloads SPIR-V shader binaries, rebuilding the graphics pipeline and material sets.
    pub fn reload_shaders(&mut self, shaders: &ShaderBinaryPair) -> Result<(), RenderError> {
        let new_pipeline = StaticPbrPipeline::create(
            &self.ctx.device,
            shaders,
            self.color_format,
            vk::Format::D32_SFLOAT,
            MAX_MATERIAL_SETS,
        )?;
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
        Ok(())
    }

    pub fn resize_window(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        let Some(sc) = self.swapchain.as_mut() else {
            return Err(RenderError::NoSwapchain);
        };
        sc.recreate(&self.ctx, width, height)
    }

    /// Idempotent GPU teardown executed strictly in reverse creation order.
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.ctx.wait_idle();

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
        if let Some(mut pf) = self.postfx.take() {
            pf.destroy(&self.ctx.device);
        }
        self.pipeline.destroy(&self.ctx.device);
        self.profiler.destroy(&self.ctx.device);
        if let Some(mut sc) = self.swapchain.take() {
            sc.destroy(&self.ctx);
        }
        self.ctx.destroy();
    }
}

impl Drop for VkRenderer {
    fn drop(&mut self) {
        self.shutdown();
    }
}
