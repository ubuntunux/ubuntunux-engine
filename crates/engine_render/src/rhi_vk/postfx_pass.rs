//! Complete Phase 7-E `TAAU + RCAS` & Cinematic/Artistic Post-FX Runner.

use crate::passes::{
    BloomGodRaysConfig, BokehDofConfig, MotionBlurConfig, Retro16BitConfig, StylizedOutlineConfig,
    TaauRcasConfig, TonemapGradeConfig,
};
use crate::rhi::{CpuMeshData, CpuTextureData, RenderError};
use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{
    GBufferPushConstants, GlobalBindlessTable, GlobalFrameUniform, InstanceDataGpu,
    MaterialDataGpu, as_pod_bytes,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::env_scene_setup::SkyCompositeUniform;
use crate::rhi_vk::gbuffer_targets::{GBufferPipeline, GBufferTargets, readback_image_bytes};
use crate::rhi_vk::postfx_record::{record_bake_luts_once, record_postfx_chain};
use crate::rhi_vk::postfx_setup::{Phase7eShaderBlobs, PostFxGpuResources};
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::GpuImage;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use core_schema::GpuPassTimingReport;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PostFxChainConfig {
    pub taau: TaauRcasConfig,
    pub rcas_enabled: bool,
    pub motion_blur: MotionBlurConfig,
    pub dof: BokehDofConfig,
    pub bloom_rays: BloomGodRaysConfig,
    pub tonemap: TonemapGradeConfig,
    pub outline: StylizedOutlineConfig,
    pub retro: Retro16BitConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PostFxPassReport {
    pub display_width: u32,
    pub display_height: u32,
    pub internal_width: u32,
    pub internal_height: u32,
    pub adapted_exposure: f32,
    pub total_gpu_ms: f64,
    pub passes: Vec<GpuPassTimingReport>,
    pub vvl_errors: u32,
    pub vvl_warnings: u32,
}

pub struct PostFxChainPass {
    ctx: VkContext,
    profiler: VkGpuProfiler,
    bindless: GlobalBindlessTable,
    arena: GeometryArena,
    targets: GBufferTargets,
    gbuf_pipe: GBufferPipeline,
    fx: PostFxGpuResources,
    disp_w: u32,
    disp_h: u32,
    textures: Vec<GpuImage>,
    luts_baked: bool,
    shut_down: bool,
}

impl PostFxChainPass {
    pub fn new_headless(
        disp_w: u32,
        disp_h: u32,
        int_w: u32,
        int_h: u32,
        max_instances: usize,
        sh: &Phase7eShaderBlobs<'_>,
    ) -> Result<Self, RenderError> {
        let ctx = VkContext::new("ubuntunux-postfx-7e", true, true, &[], false)?;
        let dev = &ctx.device;
        let profiler =
            VkGpuProfiler::new(dev, ctx.timestamp_period_ns, ctx.timestamp_valid_bits, 32);
        let bindless = GlobalBindlessTable::create(&ctx, max_instances, 16, 64)?;
        let arena = GeometryArena::create(&ctx, 131_072, 262_144)?;
        let targets = GBufferTargets::create(&ctx, int_w, int_h)?;
        let gbuf_pipe = GBufferPipeline::create(dev, bindless.set_layout, sh.gbuffer_standard)?;
        let fx = PostFxGpuResources::create(
            &ctx,
            disp_w,
            disp_h,
            int_w,
            int_h,
            targets.depth.view,
            targets.rt0_albedo.view,
            targets.rt2_normal.view,
            targets.rt3_velocity.view,
            sh,
        )?;
        Ok(Self {
            ctx,
            profiler,
            bindless,
            arena,
            targets,
            gbuf_pipe,
            fx,
            disp_w,
            disp_h,
            textures: Vec::new(),
            luts_baked: false,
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

    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub fn execute_frame(
        &mut self,
        frame: &GlobalFrameUniform,
        instances: &[InstanceDataGpu],
        materials: &[MaterialDataGpu],
        draws: &[(MeshArenaSlice, u32)],
        inv_view_proj_cam_rel: [[f32; 4]; 4],
        jitter_ndc: [f32; 2],
        reset_history: bool,
        cfg: &PostFxChainConfig,
    ) -> Result<(PostFxPassReport, Vec<u8>), RenderError> {
        let id = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        self.bindless
            .upload_frame_data(&self.ctx, frame, instances, materials, &[id], &[id])?;
        let sky_u = SkyCompositeUniform {
            inv_view_proj_cam_rel,
            sun_dir_intensity: [0.42, 0.36, 0.83, 1.35],
            moon_dir_intensity: [-0.45, -0.35, -0.82, 0.05],
            sky_params: [0.42, 1.0, 1.5, 0.0],
            screen_size_inv: [
                self.targets.width as f32,
                self.targets.height as f32,
                1.0 / self.targets.width as f32,
                1.0 / self.targets.height as f32,
            ],
            camera_params: [0.2, 160.0, 0.004, 0.76],
        };
        let d = &self.ctx.device;
        self.fx
            .sky_ubo
            .write_bytes(d, as_pod_bytes(std::slice::from_ref(&sky_u)))?;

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
            d.begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
            self.profiler.reset_for_frame(d, cmd);
        }
        if !self.luts_baked {
            record_bake_luts_once(d, cmd, &self.fx);
            self.luts_baked = true;
        }
        self.record_gbuffer(cmd, draws);
        let d = &self.ctx.device;
        record_postfx_chain(
            d,
            cmd,
            &mut self.profiler,
            &self.fx,
            self.targets.depth.image,
            self.targets.rt0_albedo.image,
            self.targets.rt2_normal.image,
            self.targets.rt3_velocity.image,
            self.targets.width,
            self.targets.height,
            self.disp_w,
            self.disp_h,
            jitter_ndc,
            reset_history,
            cfg,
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
        let mut exp_raw = [0u8; 16];
        self.fx.exposure_ssbo.read_bytes(d, &mut exp_raw)?;
        let adapted_exposure = f32::from_le_bytes([exp_raw[4], exp_raw[5], exp_raw[6], exp_raw[7]]);
        let rgba8 = readback_image_bytes(
            &self.ctx,
            self.fx.ldr_c.image,
            self.disp_w,
            self.disp_h,
            4,
            vk::ImageLayout::GENERAL,
        )?;
        let (vvl_errors, vvl_warnings) = self.ctx.validation_counts();
        Ok((
            PostFxPassReport {
                display_width: self.disp_w,
                display_height: self.disp_h,
                internal_width: self.targets.width,
                internal_height: self.targets.height,
                adapted_exposure,
                total_gpu_ms,
                passes,
                vvl_errors,
                vvl_warnings,
            },
            rgba8,
        ))
    }

    #[allow(unsafe_code)]
    fn record_gbuffer(&mut self, cmd: vk::CommandBuffer, draws: &[(MeshArenaSlice, u32)]) {
        let d = &self.ctx.device;
        let (w, h) = (self.targets.width, self.targets.height);
        for img in [
            self.targets.rt0_albedo.image,
            self.targets.rt1_material.image,
            self.targets.rt2_normal.image,
            self.targets.rt3_velocity.image,
        ] {
            barrier_color(
                d,
                cmd,
                img,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
            );
        }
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
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
            vk::PipelineStageFlags2::TOP_OF_PIPE,
            vk::AccessFlags2::NONE,
            vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
        );
        let clr = |v, rgba| {
            vk::RenderingAttachmentInfo::default()
                .image_view(v)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(vk::ClearValue {
                    color: vk::ClearColorValue { float32: rgba },
                })
        };
        let atts = [
            clr(self.targets.rt0_albedo.view, [0.0, 0.0, 0.0, 0.0]),
            clr(self.targets.rt1_material.view, [0.5, 0.0, 0.5, 0.5]),
            clr(self.targets.rt2_normal.view, [0.5, 1.0, 0.5, 0.0]),
            clr(self.targets.rt3_velocity.view, [0.0, 0.0, 0.0, 0.0]),
        ];
        let d_att = vk::RenderingAttachmentInfo::default()
            .image_view(self.targets.depth.view)
            .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue {
                    depth: 0.0,
                    stencil: 0,
                },
            });
        let extent = vk::Extent2D {
            width: w,
            height: h,
        };
        let r_info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent,
            })
            .layer_count(1)
            .color_attachments(&atts)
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
            extent,
        }];
        unsafe {
            d.cmd_begin_rendering(cmd, &r_info);
            d.cmd_set_viewport(cmd, 0, &vp);
            d.cmd_set_scissor(cmd, 0, &sc);
            d.cmd_bind_pipeline(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.gbuf_pipe.pipeline,
            );
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.gbuf_pipe.pipeline_layout,
                0,
                &[self.bindless.descriptor_set],
                &[],
            );
            d.cmd_push_constants(
                cmd,
                self.gbuf_pipe.pipeline_layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                as_pod_bytes(std::slice::from_ref(&pc)),
            );
            d.cmd_bind_vertex_buffers(cmd, 0, &[self.arena.vertex_buffer.buffer], &[0]);
            d.cmd_bind_index_buffer(
                cmd,
                self.arena.index_buffer.buffer,
                0,
                vk::IndexType::UINT32,
            );
            for &(sl, idx) in draws {
                d.cmd_draw_indexed(
                    cmd,
                    sl.index_count,
                    1,
                    sl.first_index,
                    sl.vertex_offset,
                    idx,
                );
            }
            d.cmd_end_rendering(cmd);
        }
    }

    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.ctx.wait_idle();
        let dev = &self.ctx.device;
        self.fx.destroy(dev);
        self.gbuf_pipe.destroy(dev);
        self.targets.destroy(dev);
        self.arena.destroy(dev);
        for mut tex in std::mem::take(&mut self.textures) {
            tex.destroy(dev);
        }
        self.bindless.destroy(dev);
        self.profiler.destroy(dev);
        self.ctx.destroy();
    }
}

impl Drop for PostFxChainPass {
    fn drop(&mut self) {
        self.shutdown();
    }
}
