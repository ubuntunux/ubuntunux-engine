//! Complete Phase 7-D Environment Runner (`Bruneton Atmosphere`, `3D Froxel Volumetric Fog`,
//! `FFT Ocean Spectrum`, unified `water_surface.slang`, and `forward_stylized_fx.slang`).

use crate::capture::encode_rgba8_png;
use crate::passes::{AtmosphereParams, FroxelFogConfig, OceanWaterConfig};
use crate::rhi::{CpuMeshData, RenderError};
use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{
    GBufferPushConstants, GlobalBindlessTable, GlobalFrameUniform, InstanceDataGpu,
    MaterialDataGpu, as_pod_bytes,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::env_scene_record::{record_compute_env, record_translucent_pass};
use crate::rhi_vk::env_scene_setup::{
    EnvGpuResources, FogLightGpu, Phase7dShaderBlobs, SkyCompositeUniform,
};
use crate::rhi_vk::gbuffer_targets::{GBufferPipeline, GBufferTargets, readback_image_bytes};
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use crate::rhi_vk::volume_image::decode_rgba16f_to_srgb_rgba8;
use ash::vk;
use core_schema::GpuPassTimingReport;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EnvironmentPassReport {
    pub width: u32,
    pub height: u32,
    pub opaque_draws: u32,
    pub water_draws: u32,
    pub fx_draws: u32,
    pub fog_enabled: bool,
    pub total_gpu_ms: f64,
    pub passes: Vec<GpuPassTimingReport>,
    pub vvl_errors: u32,
    pub vvl_warnings: u32,
}

#[derive(Clone, Copy)]
pub struct TranslucentDrawRef {
    pub slice: MeshArenaSlice,
    pub instance_index: u32,
}

pub struct EnvironmentScenePass {
    ctx: VkContext,
    profiler: VkGpuProfiler,
    bindless: GlobalBindlessTable,
    arena: GeometryArena,
    targets: GBufferTargets,
    gbuf_pipe: GBufferPipeline,
    env: EnvGpuResources,
    shut_down: bool,
}

impl EnvironmentScenePass {
    pub fn new_headless(
        width: u32,
        height: u32,
        max_instances: usize,
        sh: &Phase7dShaderBlobs<'_>,
    ) -> Result<Self, RenderError> {
        let ctx = VkContext::new("ubuntunux-env-7d", true, true, &[], false)?;
        let dev = &ctx.device;
        let profiler =
            VkGpuProfiler::new(dev, ctx.timestamp_period_ns, ctx.timestamp_valid_bits, 24);
        let bindless = GlobalBindlessTable::create(&ctx, max_instances, 32, 64)?;
        let arena = GeometryArena::create(&ctx, 131_072, 262_144)?;
        let targets = GBufferTargets::create(&ctx, width, height)?;
        let gbuf_pipe = GBufferPipeline::create(dev, bindless.set_layout, sh.gbuffer_standard)?;
        let env = EnvGpuResources::create(
            &ctx,
            width,
            height,
            bindless.set_layout,
            targets.depth.view,
            targets.rt0_albedo.view,
            targets.rt2_normal.view,
            sh,
        )?;
        Ok(Self {
            ctx,
            profiler,
            bindless,
            arena,
            targets,
            gbuf_pipe,
            env,
            shut_down: false,
        })
    }

    pub fn append_mesh(&mut self, mesh: &CpuMeshData) -> Result<MeshArenaSlice, RenderError> {
        self.arena.append_mesh(&self.ctx, mesh)
    }

    #[allow(unsafe_code, clippy::too_many_arguments, clippy::type_complexity)]
    pub fn execute_environment_scene(
        &mut self,
        frame: &GlobalFrameUniform,
        instances: &[InstanceDataGpu],
        materials: &[MaterialDataGpu],
        opaque_draws: &[TranslucentDrawRef],
        water_draws: &[TranslucentDrawRef],
        fx_draws: &[TranslucentDrawRef],
        inv_view_proj_cam_rel: [[f32; 4]; 4],
        atmo: &AtmosphereParams,
        fog: &FroxelFogConfig,
        ocean: &OceanWaterConfig,
        time_sec: f32,
        capture_luts: bool,
    ) -> Result<(EnvironmentPassReport, Vec<u8>, Vec<(String, Vec<u8>)>), RenderError> {
        let id = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        self.bindless
            .upload_frame_data(&self.ctx, frame, instances, materials, &[id], &[id])?;

        let (w, h) = (self.targets.width, self.targets.height);
        let sky_u = SkyCompositeUniform {
            inv_view_proj_cam_rel,
            sun_dir_intensity: [
                atmo.sun_dir[0],
                atmo.sun_dir[1],
                atmo.sun_dir[2],
                atmo.sun_intensity,
            ],
            moon_dir_intensity: [
                atmo.moon_dir[0],
                atmo.moon_dir[1],
                atmo.moon_dir[2],
                atmo.moon_intensity,
            ],
            sky_params: [
                atmo.cloud_coverage,
                atmo.exposure,
                time_sec,
                if fog.enabled { 1.0 } else { 0.0 },
            ],
            screen_size_inv: frame.screen_size_inv,
            camera_params: [0.2, 160.0, atmo.aerial_perspective_scale, atmo.mie_g],
        };
        let d = &self.ctx.device;
        self.env
            .sky_ubo
            .write_bytes(d, as_pod_bytes(std::slice::from_ref(&sky_u)))?;
        let fog_lights = [FogLightGpu {
            position_radius: [0.0, 2.0, 14.0, 10.0],
            color_intensity: [1.0, 0.55, 0.22, 1.2],
        }];
        self.env
            .fog_lights_ssbo
            .write_bytes(d, as_pod_bytes(&fog_lights))?;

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
        record_opaque_pass(
            d,
            cmd,
            &mut self.profiler,
            &self.targets,
            &self.gbuf_pipe,
            self.bindless.descriptor_set,
            &self.arena,
            opaque_draws,
        );
        record_compute_env(
            d,
            cmd,
            &mut self.profiler,
            &self.targets,
            &self.env,
            atmo,
            fog,
            ocean,
            time_sec,
        );
        record_translucent_pass(
            d,
            cmd,
            &mut self.profiler,
            &self.targets,
            &self.env,
            self.bindless.descriptor_set,
            &self.arena,
            water_draws,
            fx_draws,
        );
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
        let hdr_raw = readback_image_bytes(
            &self.ctx,
            self.env.hdr_main.image,
            w,
            h,
            8,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        )?;
        let rgba8 = decode_rgba16f_to_srgb_rgba8(&hdr_raw, 1.0);
        let mut extras = Vec::new();
        if capture_luts {
            let ro = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
            let trans_raw =
                readback_image_bytes(&self.ctx, self.env.transmittance_lut.image, 256, 64, 8, ro)?;
            extras.push((
                "atmo_transmittance_lut.png".to_owned(),
                encode_rgba8_png(&decode_rgba16f_to_srgb_rgba8(&trans_raw, 1.5), 256, 64)?,
            ));
            let frox_rgba = self
                .env
                .froxel_integrated
                .readback_slice_rgba8(&self.ctx, 16, ro, 2.2)?;
            extras.push((
                "froxel_fog_slice.png".to_owned(),
                encode_rgba8_png(&frox_rgba, 80, 45)?,
            ));
            let ocean_raw =
                readback_image_bytes(&self.ctx, self.env.ocean_disp.image, 128, 128, 8, ro)?;
            extras.push((
                "fft_ocean_disp_foam.png".to_owned(),
                encode_rgba8_png(&decode_rgba16f_to_srgb_rgba8(&ocean_raw, 2.5), 128, 128)?,
            ));
        }
        let (vvl_errors, vvl_warnings) = self.ctx.validation_counts();
        let report = EnvironmentPassReport {
            width: w,
            height: h,
            opaque_draws: opaque_draws.len() as u32,
            water_draws: water_draws.len() as u32,
            fx_draws: fx_draws.len() as u32,
            fog_enabled: fog.enabled,
            total_gpu_ms,
            passes,
            vvl_errors,
            vvl_warnings,
        };
        Ok((report, rgba8, extras))
    }

    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.ctx.wait_idle();
        let dev = &self.ctx.device;
        self.env.destroy(dev);
        self.gbuf_pipe.destroy(dev);
        self.targets.destroy(dev);
        self.arena.destroy(dev);
        self.bindless.destroy(dev);
        self.profiler.destroy(dev);
        self.ctx.destroy();
    }
}

impl Drop for EnvironmentScenePass {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[allow(unsafe_code, clippy::too_many_arguments)]
fn record_opaque_pass(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    targets: &GBufferTargets,
    gbuf_pipe: &GBufferPipeline,
    bindless_set: vk::DescriptorSet,
    arena: &GeometryArena,
    opaque_draws: &[TranslucentDrawRef],
) {
    let (w, h) = (targets.width, targets.height);
    let p = profiler.begin_pass(d, cmd, "opaque_crater_gbuffer");
    for img in [
        targets.rt0_albedo.image,
        targets.rt1_material.image,
        targets.rt2_normal.image,
        targets.rt3_velocity.image,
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
        targets.depth.image,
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
        clr(targets.rt0_albedo.view, [0.0, 0.0, 0.0, 0.0]),
        clr(targets.rt1_material.view, [0.7, 0.0, 0.5, 0.5]),
        clr(targets.rt2_normal.view, [0.5, 1.0, 0.5, 0.0]),
        clr(targets.rt3_velocity.view, [0.0, 0.0, 0.0, 0.0]),
    ];
    let d_att = vk::RenderingAttachmentInfo::default()
        .image_view(targets.depth.view)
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
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, gbuf_pipe.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::GRAPHICS,
            gbuf_pipe.pipeline_layout,
            0,
            &[bindless_set],
            &[],
        );
        d.cmd_push_constants(
            cmd,
            gbuf_pipe.pipeline_layout,
            vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
            0,
            as_pod_bytes(std::slice::from_ref(&pc)),
        );
        d.cmd_bind_vertex_buffers(cmd, 0, &[arena.vertex_buffer.buffer], &[0]);
        d.cmd_bind_index_buffer(cmd, arena.index_buffer.buffer, 0, vk::IndexType::UINT32);
        for dr in opaque_draws {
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
