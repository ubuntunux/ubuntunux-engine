//! Complete Phase 7-C Deferred Lighting Runner (`Decals`, `Dynamic Cubemap IBL`,
//! `GTAO/Bent-Normal`, `SSR`, `SSGI`, and `Multi-Light Deferred Composite`).

use crate::capture::encode_rgba8_png;
use crate::passes::{DeferredDecalGpu, DeferredLightingUniform, LightDataGpu, ScreenSpaceGiConfig};
use crate::rhi::{CpuMeshData, CpuTextureData, RenderError, ShaderBinaryPair};
use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{
    GBufferPushConstants, GlobalBindlessTable, GlobalFrameUniform, InstanceDataGpu,
    MaterialDataGpu, as_pod_bytes,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_setup::{
    DeferredComputeResources, GiCameraUbo, barrier_color, record_gbuffer_pass,
};
use crate::rhi_vk::gbuffer_targets::{GBufferPipeline, GBufferTargets, readback_image_bytes};
use crate::rhi_vk::ibl_probe::DynamicCubemapIbl;
use crate::rhi_vk::indirect::HiZIndirectCuller;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::GpuImage;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use core_schema::GpuPassTimingReport;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeferredPassReport {
    pub width: u32,
    pub height: u32,
    pub total_instances: u32,
    pub visible_instances: u32,
    pub decal_count: u32,
    pub light_count: u32,
    pub sky_blend_ratio: f32,
    pub total_gpu_ms: f64,
    pub passes: Vec<GpuPassTimingReport>,
    pub vvl_errors: u32,
    pub vvl_warnings: u32,
}

pub struct Phase7cShaderBlobs<'a> {
    pub gbuffer_standard: &'a ShaderBinaryPair,
    pub minz_spv: &'a [u32],
    pub cull_spv: &'a [u32],
    pub decal_spv: &'a [u32],
    pub gtao_spv: &'a [u32],
    pub ssr_spv: &'a [u32],
    pub ssgi_spv: &'a [u32],
    pub blend_cube_spv: &'a [u32],
    pub convolve_cube_spv: &'a [u32],
    pub prefilter_cube_spv: &'a [u32],
    pub deferred_lit_spv: &'a [u32],
}

/// Complete headless Phase 7-C Deferred Lighting + GI + Dynamic IBL renderer.
pub struct DeferredLightingPass {
    ctx: VkContext,
    profiler: VkGpuProfiler,
    bindless: GlobalBindlessTable,
    arena: GeometryArena,
    culler: HiZIndirectCuller,
    targets: GBufferTargets,
    standard_pipe: GBufferPipeline,
    ibl: DynamicCubemapIbl,
    compute: DeferredComputeResources,
    textures: Vec<GpuImage>,
    shut_down: bool,
}

impl DeferredLightingPass {
    pub fn new_headless(
        width: u32,
        height: u32,
        max_instances: usize,
        max_decals: usize,
        max_lights: usize,
        sh: &Phase7cShaderBlobs<'_>,
    ) -> Result<Self, RenderError> {
        let ctx = VkContext::new("ubuntunux-deferred-7c", true, true, &[], false)?;
        let dev = &ctx.device;
        let profiler =
            VkGpuProfiler::new(dev, ctx.timestamp_period_ns, ctx.timestamp_valid_bits, 24);
        let bindless = GlobalBindlessTable::create(&ctx, max_instances, 32, 64)?;
        let arena = GeometryArena::create(&ctx, 131_072, 262_144)?;
        let culler = HiZIndirectCuller::create(
            &ctx,
            width,
            height,
            max_instances,
            sh.minz_spv,
            "main",
            sh.cull_spv,
            "main",
        )?;
        let targets = GBufferTargets::create(&ctx, width, height)?;
        let standard_pipe = GBufferPipeline::create(dev, bindless.set_layout, sh.gbuffer_standard)?;
        let ibl = DynamicCubemapIbl::create(
            &ctx,
            64,
            32,
            64,
            sh.blend_cube_spv,
            "main",
            sh.convolve_cube_spv,
            "main",
            sh.prefilter_cube_spv,
            "main",
        )?;
        let compute = DeferredComputeResources::create(
            &ctx, width, height, max_decals, max_lights, &targets, &ibl, sh,
        )?;
        Ok(Self {
            ctx,
            profiler,
            bindless,
            arena,
            culler,
            targets,
            standard_pipe,
            ibl,
            compute,
            textures: Vec::new(),
            shut_down: false,
        })
    }

    pub fn append_mesh(&mut self, mesh: &CpuMeshData) -> Result<MeshArenaSlice, RenderError> {
        self.arena.append_mesh(&self.ctx, mesh)
    }

    pub fn register_texture(&mut self, tex: &CpuTextureData) -> Result<u32, RenderError> {
        let gpu = GpuImage::upload_texture(&self.ctx, tex)?;
        let slot = self.bindless.register_texture(&self.ctx, gpu.view)?;
        self.textures.push(gpu);
        Ok(slot)
    }

    #[allow(unsafe_code, clippy::too_many_arguments, clippy::type_complexity)]
    pub fn execute_deferred_scene(
        &mut self,
        frame: &GlobalFrameUniform,
        instances: &[InstanceDataGpu],
        materials: &[MaterialDataGpu],
        frustum_planes: [[f32; 4]; 6],
        inv_view_proj_cam_rel: [[f32; 4]; 4],
        decals: &[DeferredDecalGpu],
        lights: &[LightDataGpu],
        lit_uniform: &DeferredLightingUniform,
        gi_cfg: &ScreenSpaceGiConfig,
        sky_blend_ratio: f32,
        frame_index: u32,
    ) -> Result<(DeferredPassReport, Vec<(String, Vec<u8>)>, Vec<u8>), RenderError> {
        let id = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        self.bindless
            .upload_frame_data(&self.ctx, frame, instances, materials, &[id], &[id])?;
        let d = &self.ctx.device;
        self.compute
            .decal_cam_ubo
            .write_bytes(d, as_pod_bytes(&inv_view_proj_cam_rel))?;
        if !decals.is_empty() {
            self.compute
                .decal_ssbo
                .write_bytes(d, as_pod_bytes(decals))?;
        }
        let gi_cam = GiCameraUbo {
            view_cam_rel: frame.view_cam_rel,
            inv_view_proj_cam_rel,
            view_proj_cam_rel: frame.view_proj_cam_rel,
        };
        self.compute
            .gi_cam_ubo
            .write_bytes(d, as_pod_bytes(std::slice::from_ref(&gi_cam)))?;
        self.compute
            .lit_ubo
            .write_bytes(d, as_pod_bytes(std::slice::from_ref(lit_uniform)))?;
        if !lights.is_empty() {
            self.compute
                .light_ssbo
                .write_bytes(d, as_pod_bytes(lights))?;
        }

        let (w, h) = (self.targets.width, self.targets.height);
        let screen = [w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32];
        let inst_count = instances.len() as u32;
        let gb_pc = GBufferPushConstants {
            archetype_flags: 0,
            frame_index,
            dither_override: 0.0,
            pad: 0.0,
        };
        let cmd = unsafe {
            d.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(self.ctx.command_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];

        unsafe {
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            d.begin_command_buffer(cmd, &begin)
                .map_err(|e| RenderError::Vulkan(e.to_string()))?;
            self.profiler.reset_for_frame(d, cmd);

            let p = self.profiler.begin_pass(d, cmd, "hiz_cull");
            self.culler.record_cull_instances(
                d,
                cmd,
                self.bindless.instance_ssbo.buffer,
                inst_count,
                frustum_planes,
                0.2,
                false,
            );
            self.profiler.end_pass(d, cmd, p);

            let p = self.profiler.begin_pass(d, cmd, "gbuffer_4mrt_indirect");
            record_gbuffer_pass(
                d,
                cmd,
                &self.targets,
                &self.standard_pipe,
                self.bindless.descriptor_set,
                &self.arena,
                &self.culler,
                inst_count,
                &gb_pc,
            );
            self.profiler.end_pass(d, cmd, p);

            cmd_image_barrier2_ex(
                d,
                cmd,
                self.targets.depth.image,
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
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_READ,
            );
            let p = self.profiler.begin_pass(d, cmd, "generate_min_z");
            self.culler
                .record_build_hiz(d, cmd, self.targets.depth.view, w, h);
            self.profiler.end_pass(d, cmd, p);
        }
        self.record_lighting_passes(
            cmd,
            screen,
            decals.len() as u32,
            gi_cfg,
            sky_blend_ratio,
            frame_index,
        );
        let d = &self.ctx.device;
        unsafe {
            d.end_command_buffer(cmd)
                .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        }

        let fence = unsafe { d.create_fence(&vk::FenceCreateInfo::default(), None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let submit = unsafe {
            d.queue_submit(
                self.ctx.graphics_queue,
                &[vk::SubmitInfo::default().command_buffers(&[cmd])],
                fence,
            )
            .and_then(|_| d.wait_for_fences(&[fence], true, u64::MAX))
        };
        unsafe {
            d.destroy_fence(fence, None);
            d.free_command_buffers(self.ctx.command_pool, &[cmd]);
        }
        submit.map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let (total_gpu_ms, passes) = self.profiler.resolve(d);
        let visible_instances = self.culler.read_visible_count(d)?;
        let (aovs, lit_rgba) = self.readback_aovs(w, h)?;
        let (vvl_errors, vvl_warnings) = self.ctx.validation_counts();
        let report = DeferredPassReport {
            width: w,
            height: h,
            total_instances: inst_count,
            visible_instances,
            decal_count: decals.len() as u32,
            light_count: lights.len() as u32,
            sky_blend_ratio,
            total_gpu_ms,
            passes,
            vvl_errors,
            vvl_warnings,
        };
        Ok((report, aovs, lit_rgba))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_lighting_passes(
        &mut self,
        cmd: vk::CommandBuffer,
        screen: [f32; 4],
        decal_count: u32,
        gi_cfg: &ScreenSpaceGiConfig,
        sky_blend_ratio: f32,
        frame_index: u32,
    ) {
        let d = &self.ctx.device;
        let (w, h) = (self.targets.width, self.targets.height);
        let c = &self.compute;
        let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
        let rw = vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE;
        barrier_color(
            d,
            cmd,
            self.targets.rt2_normal.image,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::AccessFlags2::SHADER_READ,
            comp,
        );
        barrier_color(
            d,
            cmd,
            self.targets.rt0_albedo.image,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::GENERAL,
            rw,
            comp,
        );
        barrier_color(
            d,
            cmd,
            self.targets.rt1_material.image,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::GENERAL,
            rw,
            comp,
        );
        if decal_count > 0 {
            let p = self.profiler.begin_pass(d, cmd, "deferred_decals");
            let pc = [
                screen[0].to_bits(),
                screen[1].to_bits(),
                screen[2].to_bits(),
                screen[3].to_bits(),
                decal_count,
                0,
                0,
                0,
            ];
            c.decal_stage.dispatch(d, cmd, as_pod_bytes(&pc), w, h);
            self.profiler.end_pass(d, cmd, p);
        }
        for img in [
            self.targets.rt0_albedo.image,
            self.targets.rt1_material.image,
        ] {
            barrier_color(
                d,
                cmd,
                img,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags2::SHADER_READ,
                comp,
            );
        }
        let p = self.profiler.begin_pass(d, cmd, "dynamic_ibl");
        self.ibl.record_update_ibl(d, cmd, sky_blend_ratio, 0.35);
        self.profiler.end_pass(d, cmd, p);
        for img in [
            c.gtao_img.image,
            c.ssr_img.image,
            c.ssgi_img.image,
            c.lit_img.image,
        ] {
            barrier_color(
                d,
                cmd,
                img,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                vk::AccessFlags2::SHADER_WRITE,
                comp,
            );
        }
        let p = self.profiler.begin_pass(d, cmd, "gtao_bent_normal");
        let gpc = [
            screen[0],
            screen[1],
            screen[2],
            screen[3],
            gi_cfg.gtao_radius_m,
            gi_cfg.gtao_power,
            gi_cfg.gtao_bias,
            frame_index as f32,
        ];
        c.gtao_stage.dispatch(d, cmd, as_pod_bytes(&gpc), w, h);
        self.profiler.end_pass(d, cmd, p);
        let p = self.profiler.begin_pass(d, cmd, "ssr_trace");
        let spc = [
            screen[0],
            screen[1],
            screen[2],
            screen[3],
            gi_cfg.ssr_max_distance_m,
            gi_cfg.ssr_thickness_m,
            gi_cfg.ssr_roughness_cutoff,
            gi_cfg.ssr_intensity,
        ];
        c.ssr_stage.dispatch(d, cmd, as_pod_bytes(&spc), w, h);
        self.profiler.end_pass(d, cmd, p);
        let p = self.profiler.begin_pass(d, cmd, "ssgi_trace");
        let ipc = [
            screen[0],
            screen[1],
            screen[2],
            screen[3],
            gi_cfg.ssgi_radius_m,
            gi_cfg.ssgi_intensity,
            gi_cfg.ssgi_thickness_m,
            frame_index as f32,
        ];
        c.ssgi_stage.dispatch(d, cmd, as_pod_bytes(&ipc), w, h);
        self.profiler.end_pass(d, cmd, p);
        for img in [c.gtao_img.image, c.ssr_img.image, c.ssgi_img.image] {
            barrier_color(
                d,
                cmd,
                img,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags2::SHADER_READ,
                comp,
            );
        }
        let p = self.profiler.begin_pass(d, cmd, "deferred_lighting");
        c.lit_stage.dispatch(d, cmd, &[], w, h);
        self.profiler.end_pass(d, cmd, p);
    }

    #[allow(clippy::type_complexity)]
    fn readback_aovs(
        &self,
        w: u32,
        h: u32,
    ) -> Result<(Vec<(String, Vec<u8>)>, Vec<u8>), RenderError> {
        let c = &self.compute;
        let lit_rgba = readback_image_bytes(
            &self.ctx,
            c.lit_img.image,
            w,
            h,
            4,
            vk::ImageLayout::GENERAL,
        )?;
        let ro = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        let mut gtao_rgba = readback_image_bytes(&self.ctx, c.gtao_img.image, w, h, 4, ro)?;
        let mut ssr_rgba = readback_image_bytes(&self.ctx, c.ssr_img.image, w, h, 4, ro)?;
        let mut ssgi_rgba = readback_image_bytes(&self.ctx, c.ssgi_img.image, w, h, 4, ro)?;
        for px in gtao_rgba.chunks_exact_mut(4) {
            let ao = px[3];
            px[0] = ((px[0] as u16 * ao as u16) / 255) as u8;
            px[1] = ((px[1] as u16 * ao as u16) / 255) as u8;
            px[2] = ((px[2] as u16 * ao as u16) / 255) as u8;
            px[3] = 255;
        }
        for px in ssr_rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
        for px in ssgi_rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let aovs = vec![
            (
                "lit_final.png".to_owned(),
                encode_rgba8_png(&lit_rgba, w, h)?,
            ),
            (
                "gtao_bent_normal.png".to_owned(),
                encode_rgba8_png(&gtao_rgba, w, h)?,
            ),
            ("ssr.png".to_owned(), encode_rgba8_png(&ssr_rgba, w, h)?),
            ("ssgi.png".to_owned(), encode_rgba8_png(&ssgi_rgba, w, h)?),
        ];
        Ok((aovs, lit_rgba))
    }

    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.ctx.wait_idle();
        let dev = &self.ctx.device;
        self.compute.destroy(dev);
        self.ibl.destroy(dev);
        self.standard_pipe.destroy(dev);
        self.targets.destroy(dev);
        self.culler.destroy(dev);
        self.arena.destroy(dev);
        for mut tex in std::mem::take(&mut self.textures) {
            tex.destroy(dev);
        }
        self.bindless.destroy(dev);
        self.profiler.destroy(dev);
        self.ctx.destroy();
    }
}

impl Drop for DeferredLightingPass {
    fn drop(&mut self) {
        self.shutdown();
    }
}
