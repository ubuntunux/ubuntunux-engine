//! Vulkan 1.3 GPU Compute Particle + Forward Translucent Ribbon Trail Pass (`Phase 9-B`).

use crate::passes::{
    FxTranslucentPushConstants, FxVertex, GpuParticleState, ParticleSimPushConstants,
};
use crate::rhi::{CpuMeshData, CpuTextureData, RenderError};
use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{
    GlobalBindlessTable, GlobalFrameUniform, InstanceDataGpu, MaterialDataGpu, as_pod_bytes,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::gbuffer_targets::{GBufferPipeline, GBufferTargets, readback_image_bytes};
use crate::rhi_vk::overlay_record::{record_blit_to_display, record_scene_3d};
use crate::rhi_vk::particles_setup::{FxTranslucentPipe, ParticleComputePipe, Phase9bShaderBlobs};
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use ash::vk;
use core_schema::GpuPassTimingReport;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ParticlesFxPassReport {
    pub width: u32,
    pub height: u32,
    pub fx_enabled: bool,
    pub particle_count: usize,
    pub ribbon_vertex_count: usize,
    pub sim_steps: u32,
    pub total_gpu_ms: f64,
    pub passes: Vec<GpuPassTimingReport>,
    pub vvl_errors: u32,
    pub vvl_warnings: u32,
}

/// Runs opaque G-Buffer scene + GPU compute particle sim + forward translucent FX draw (`Phase 9-B`).
pub struct ParticlesFxPass {
    ctx: VkContext,
    profiler: VkGpuProfiler,
    bindless: GlobalBindlessTable,
    arena: GeometryArena,
    targets: GBufferTargets,
    gbuf_pipe: GBufferPipeline,
    scene_color: GpuImage,
    compute_pipe: ParticleComputePipe,
    fx_pipe: FxTranslucentPipe,
    textures: Vec<GpuImage>,
    width: u32,
    height: u32,
    shut_down: bool,
}

impl ParticlesFxPass {
    pub fn new_headless(
        width: u32,
        height: u32,
        max_instances: usize,
        sh: &Phase9bShaderBlobs<'_>,
    ) -> Result<Self, RenderError> {
        let ctx = VkContext::new("ubuntunux-fx-9b", true, true, &[], false)?;
        let dev = &ctx.device;
        let profiler =
            VkGpuProfiler::new(dev, ctx.timestamp_period_ns, ctx.timestamp_valid_bits, 16);
        let bindless = GlobalBindlessTable::create(&ctx, max_instances, 32, 64)?;
        let arena = GeometryArena::create(&ctx, 131_072, 262_144)?;
        let targets = GBufferTargets::create(&ctx, width, height)?;
        let gbuf_pipe = GBufferPipeline::create(dev, bindless.set_layout, sh.gbuffer_standard)?;
        let scene_color = GpuImage::create_2d(
            &ctx,
            width,
            height,
            1,
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;
        let compute_pipe = ParticleComputePipe::create(dev, sh.particle_sim_cs)?;
        let fx_pipe = FxTranslucentPipe::create(dev, sh.fx_translucent)?;
        Ok(Self {
            ctx,
            profiler,
            bindless,
            arena,
            targets,
            gbuf_pipe,
            scene_color,
            compute_pipe,
            fx_pipe,
            textures: Vec::new(),
            width,
            height,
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
    pub fn execute_particles_frame(
        &mut self,
        frame: &GlobalFrameUniform,
        instances: &[InstanceDataGpu],
        materials: &[MaterialDataGpu],
        draws: &[(MeshArenaSlice, u32)],
        particles: &[GpuParticleState],
        ribbon_verts: &[FxVertex],
        cam_right: [f32; 3],
        cam_up: [f32; 3],
        sim_dt: f32,
        sim_steps: u32,
        fx_enabled: bool,
    ) -> Result<(ParticlesFxPassReport, Vec<u8>), RenderError> {
        let id = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        self.bindless
            .upload_frame_data(&self.ctx, frame, instances, materials, &[id], &[id])?;

        let d = &self.ctx.device;
        let props = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let (p_ssbo, p_vbo) = if fx_enabled && !particles.is_empty() {
            let p_bytes = as_pod_bytes(particles);
            let ssbo = GpuBuffer::create(
                &self.ctx,
                p_bytes.len() as u64,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                props,
            )?;
            ssbo.write_bytes(d, p_bytes)?;
            let vbo_size = (particles.len() * 6 * std::mem::size_of::<FxVertex>()) as u64;
            let vbo = GpuBuffer::create(
                &self.ctx,
                vbo_size,
                vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::VERTEX_BUFFER,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )?;
            self.compute_pipe.bind_buffers(d, ssbo.buffer, vbo.buffer);
            (Some(ssbo), Some(vbo))
        } else {
            (None, None)
        };
        let ribbon_vbo = if fx_enabled && !ribbon_verts.is_empty() {
            let r_bytes = as_pod_bytes(ribbon_verts);
            let buf = GpuBuffer::create(
                &self.ctx,
                r_bytes.len() as u64,
                vk::BufferUsageFlags::VERTEX_BUFFER,
                props,
            )?;
            buf.write_bytes(d, r_bytes)?;
            Some(buf)
        } else {
            None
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
            d.begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
            self.profiler.reset_for_frame(d, cmd);
        }

        let s_tag = self.profiler.begin_pass(d, cmd, "scene_3d_gbuf");
        record_scene_3d(
            d,
            cmd,
            &self.targets,
            &self.gbuf_pipe,
            &self.bindless,
            &self.arena,
            self.width,
            self.height,
            draws,
        );
        self.profiler.end_pass(d, cmd, s_tag);
        record_blit_to_display(
            d,
            cmd,
            self.targets.rt0_albedo.image,
            self.scene_color.image,
            self.width,
            self.height,
            self.width,
            self.height,
        );

        let has_fx = fx_enabled && (p_vbo.is_some() || ribbon_vbo.is_some());
        if has_fx {
            if p_vbo.is_some() {
                record_particle_compute(
                    d,
                    cmd,
                    &mut self.profiler,
                    &self.compute_pipe,
                    particles.len() as u32,
                    cam_right,
                    cam_up,
                    sim_dt,
                    sim_steps.max(1),
                );
            }
            barrier_color(
                d,
                cmd,
                self.scene_color.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
            );
            let f_tag = self.profiler.begin_pass(d, cmd, "forward_fx_translucent");
            self.record_fx_draw(
                d,
                cmd,
                frame.view_proj_cam_rel,
                p_vbo
                    .as_ref()
                    .map(|b| (b.buffer, (particles.len() * 6) as u32)),
                ribbon_vbo
                    .as_ref()
                    .map(|b| (b.buffer, ribbon_verts.len() as u32)),
            );
            self.profiler.end_pass(d, cmd, f_tag);
            barrier_color(
                d,
                cmd,
                self.scene_color.image,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::AccessFlags2::TRANSFER_READ,
                vk::PipelineStageFlags2::TRANSFER,
            );
        } else {
            barrier_color(
                d,
                cmd,
                self.scene_color.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::AccessFlags2::TRANSFER_READ,
                vk::PipelineStageFlags2::TRANSFER,
            );
        }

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
        if let Some(mut b) = p_ssbo {
            b.destroy(d);
        }
        if let Some(mut b) = p_vbo {
            b.destroy(d);
        }
        if let Some(mut b) = ribbon_vbo {
            b.destroy(d);
        }
        submit.map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let (total_gpu_ms, passes) = self.profiler.resolve(d);
        let mut rgba8 = readback_image_bytes(
            &self.ctx,
            self.scene_color.image,
            self.width,
            self.height,
            4,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        )?;
        for px in rgba8.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let (vvl_errors, vvl_warnings) = self.ctx.validation_counts();
        Ok((
            ParticlesFxPassReport {
                width: self.width,
                height: self.height,
                fx_enabled,
                particle_count: if fx_enabled { particles.len() } else { 0 },
                ribbon_vertex_count: if fx_enabled { ribbon_verts.len() } else { 0 },
                sim_steps: if fx_enabled { sim_steps } else { 0 },
                total_gpu_ms,
                passes,
                vvl_errors,
                vvl_warnings,
            },
            rgba8,
        ))
    }

    #[allow(unsafe_code)]
    fn record_fx_draw(
        &self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        view_proj_cam_rel: [[f32; 4]; 4],
        particle_vb: Option<(vk::Buffer, u32)>,
        ribbon_vb: Option<(vk::Buffer, u32)>,
    ) {
        let extent = vk::Extent2D {
            width: self.width,
            height: self.height,
        };
        let c_att = [vk::RenderingAttachmentInfo::default()
            .image_view(self.scene_color.view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let d_att = vk::RenderingAttachmentInfo::default()
            .image_view(self.targets.depth.view)
            .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE);
        let ri = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent,
            })
            .layer_count(1)
            .color_attachments(&c_att)
            .depth_attachment(&d_att);
        let vp = [vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: self.width as f32,
            height: self.height as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        }];
        let sc = [vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent,
        }];
        let fx_pc = FxTranslucentPushConstants { view_proj_cam_rel };
        unsafe {
            d.cmd_begin_rendering(cmd, &ri);
            d.cmd_set_viewport(cmd, 0, &vp);
            d.cmd_set_scissor(cmd, 0, &sc);
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.fx_pipe.pipeline);
            d.cmd_push_constants(
                cmd,
                self.fx_pipe.pipe_layout,
                vk::ShaderStageFlags::VERTEX,
                0,
                as_pod_bytes(std::slice::from_ref(&fx_pc)),
            );
            if let Some((buf, count)) = particle_vb {
                d.cmd_bind_vertex_buffers(cmd, 0, &[buf], &[0]);
                d.cmd_draw(cmd, count, 1, 0, 0);
            }
            if let Some((buf, count)) = ribbon_vb {
                d.cmd_bind_vertex_buffers(cmd, 0, &[buf], &[0]);
                d.cmd_draw(cmd, count, 1, 0, 0);
            }
            d.cmd_end_rendering(cmd);
        }
    }

    #[allow(unsafe_code)]
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        let d = &self.ctx.device;
        unsafe {
            let _ = d.device_wait_idle();
        }
        for t in &mut self.textures {
            t.destroy(d);
        }
        self.textures.clear();
        self.fx_pipe.destroy(d);
        self.compute_pipe.destroy(d);
        self.scene_color.destroy(d);
        self.gbuf_pipe.destroy(d);
        self.targets.destroy(d);
        self.arena.destroy(d);
        self.bindless.destroy(d);
        self.profiler.destroy(d);
    }
}

impl Drop for ParticlesFxPass {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[allow(unsafe_code, clippy::too_many_arguments)]
fn record_particle_compute(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    profiler: &mut VkGpuProfiler,
    compute_pipe: &ParticleComputePipe,
    count: u32,
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    sim_dt: f32,
    steps: u32,
) {
    let c_tag = profiler.begin_pass(d, cmd, "particle_sim_compute");
    let groups = count.div_ceil(64).max(1);
    unsafe {
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, compute_pipe.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            compute_pipe.pipe_layout,
            0,
            &[compute_pipe.desc_set],
            &[],
        );
    }
    for step in 0..steps {
        let pc = ParticleSimPushConstants {
            cam_right: [cam_right[0], cam_right[1], cam_right[2], 0.0],
            cam_up: [cam_up[0], cam_up[1], cam_up[2], 0.0],
            sim_params: [sim_dt, -4.5, 0.35, step as f32 * sim_dt],
            counts: [count, 0, 0, 0],
        };
        let next_stage = if step + 1 < steps {
            vk::PipelineStageFlags2::COMPUTE_SHADER
        } else {
            vk::PipelineStageFlags2::VERTEX_ATTRIBUTE_INPUT
        };
        let next_access = if step + 1 < steps {
            vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE
        } else {
            vk::AccessFlags2::VERTEX_ATTRIBUTE_READ
        };
        let mb = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
            .dst_stage_mask(next_stage)
            .dst_access_mask(next_access);
        let dep = vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mb));
        unsafe {
            d.cmd_push_constants(
                cmd,
                compute_pipe.pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                as_pod_bytes(std::slice::from_ref(&pc)),
            );
            d.cmd_dispatch(cmd, groups, 1, 1);
            d.cmd_pipeline_barrier2(cmd, &dep);
        }
    }
    profiler.end_pass(d, cmd, c_tag);
}
