//! Native `1.0x` GPU Overlay Runner (`0.67x` 3D scene blit + `1.0x` `DebugWire` + `UI`/`swash`/`Sprite2D`)
//! (`Phase 7-F`).

use crate::passes::DebugWireVertex;
use crate::rhi::{CpuMeshData, CpuTextureData, RenderError};
use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{
    GlobalBindlessTable, GlobalFrameUniform, InstanceDataGpu, MaterialDataGpu, as_pod_bytes,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_setup::barrier_color;
use crate::rhi_vk::gbuffer_targets::{GBufferPipeline, GBufferTargets, readback_image_bytes};
use crate::rhi_vk::overlay_record::{
    record_blit_to_display, record_debug_wire, record_scene_3d, record_ui_overlay,
};
use crate::rhi_vk::overlay_setup::{DebugWireGpuPipe, Phase7fShaderBlobs, Sprite2dGpuPipe};
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::sprite2d::Sprite2dVertex;
use ash::vk;
use core_schema::GpuPassTimingReport;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OverlayPassReport {
    pub internal_width: u32,
    pub internal_height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub overlay_enabled: bool,
    pub debug_wire_vertices: usize,
    pub ui_indices: usize,
    pub total_gpu_ms: f64,
    pub passes: Vec<GpuPassTimingReport>,
    pub vvl_errors: u32,
    pub vvl_warnings: u32,
}

/// Renders a 3D scene at `int_w × int_h` (`0.67x`), blits to `disp_w × disp_h` (`1.0x`),
/// and composites native-resolution `DebugWire` + `UI`/`swash`/`Sprite2D` overlays.
pub struct NativeOverlayPass {
    ctx: VkContext,
    profiler: VkGpuProfiler,
    bindless: GlobalBindlessTable,
    arena: GeometryArena,
    targets: GBufferTargets,
    gbuf_pipe: GBufferPipeline,
    display_img: GpuImage,
    sprite_pipe: Sprite2dGpuPipe,
    wire_pipe: DebugWireGpuPipe,
    atlas_img: Option<GpuImage>,
    textures: Vec<GpuImage>,
    int_w: u32,
    int_h: u32,
    disp_w: u32,
    disp_h: u32,
    shut_down: bool,
}

impl NativeOverlayPass {
    pub fn new_headless(
        disp_w: u32,
        disp_h: u32,
        int_w: u32,
        int_h: u32,
        max_instances: usize,
        sh: &Phase7fShaderBlobs<'_>,
    ) -> Result<Self, RenderError> {
        let ctx = VkContext::new("ubuntunux-overlay-7f", true, true, &[], false)?;
        let dev = &ctx.device;
        let profiler =
            VkGpuProfiler::new(dev, ctx.timestamp_period_ns, ctx.timestamp_valid_bits, 16);
        let bindless = GlobalBindlessTable::create(&ctx, max_instances, 32, 64)?;
        let arena = GeometryArena::create(&ctx, 131_072, 262_144)?;
        let targets = GBufferTargets::create(&ctx, int_w, int_h)?;
        let gbuf_pipe = GBufferPipeline::create(dev, bindless.set_layout, sh.gbuffer_standard)?;
        let display_img = GpuImage::create_2d(
            &ctx,
            disp_w,
            disp_h,
            1,
            vk::Format::R8G8B8A8_UNORM,
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;
        let sprite_pipe = Sprite2dGpuPipe::create(&ctx, sh.sprite_2d)?;
        let wire_pipe = DebugWireGpuPipe::create(dev, sh.debug_wire)?;
        Ok(Self {
            ctx,
            profiler,
            bindless,
            arena,
            targets,
            gbuf_pipe,
            display_img,
            sprite_pipe,
            wire_pipe,
            atlas_img: None,
            textures: Vec::new(),
            int_w,
            int_h,
            disp_w,
            disp_h,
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

    pub fn upload_ui_atlas(&mut self, atlas: &CpuTextureData) -> Result<(), RenderError> {
        let gpu = GpuImage::upload_texture(&self.ctx, atlas)?;
        self.sprite_pipe.bind_atlas(&self.ctx.device, gpu.view);
        if let Some(mut old) = self.atlas_img.replace(gpu) {
            old.destroy(&self.ctx.device);
        }
        Ok(())
    }

    fn upload_host_buf<T: Copy>(
        ctx: &VkContext,
        items: &[T],
        usage: vk::BufferUsageFlags,
    ) -> Result<Option<GpuBuffer>, RenderError> {
        if items.is_empty() {
            return Ok(None);
        }
        let bytes = as_pod_bytes(items);
        let props = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let buf = GpuBuffer::create(ctx, bytes.len() as u64, usage, props)?;
        buf.write_bytes(&ctx.device, bytes)?;
        Ok(Some(buf))
    }

    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub fn execute_frame(
        &mut self,
        frame: &GlobalFrameUniform,
        instances: &[InstanceDataGpu],
        materials: &[MaterialDataGpu],
        draws: &[(MeshArenaSlice, u32)],
        wire_verts: &[DebugWireVertex],
        ui_verts: &[Sprite2dVertex],
        ui_indices: &[u32],
        draw_overlay: bool,
    ) -> Result<(OverlayPassReport, Vec<u8>), RenderError> {
        let id = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        self.bindless
            .upload_frame_data(&self.ctx, frame, instances, materials, &[id], &[id])?;

        let wire_buf = if draw_overlay {
            Self::upload_host_buf(&self.ctx, wire_verts, vk::BufferUsageFlags::VERTEX_BUFFER)?
        } else {
            None
        };
        let (ui_vbuf, ui_ibuf) = if draw_overlay && !ui_verts.is_empty() && !ui_indices.is_empty() {
            (
                Self::upload_host_buf(&self.ctx, ui_verts, vk::BufferUsageFlags::VERTEX_BUFFER)?,
                Self::upload_host_buf(&self.ctx, ui_indices, vk::BufferUsageFlags::INDEX_BUFFER)?,
            )
        } else {
            (None, None)
        };

        let d = &self.ctx.device;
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

        let s_tag = self.profiler.begin_pass(d, cmd, "scene_3d_067x");
        record_scene_3d(
            d,
            cmd,
            &self.targets,
            &self.gbuf_pipe,
            &self.bindless,
            &self.arena,
            self.int_w,
            self.int_h,
            draws,
        );
        self.profiler.end_pass(d, cmd, s_tag);

        let b_tag = self.profiler.begin_pass(d, cmd, "blit_067x_to_1x");
        record_blit_to_display(
            d,
            cmd,
            self.targets.rt0_albedo.image,
            self.display_img.image,
            self.int_w,
            self.int_h,
            self.disp_w,
            self.disp_h,
        );
        self.profiler.end_pass(d, cmd, b_tag);

        if draw_overlay && (wire_buf.is_some() || (ui_vbuf.is_some() && ui_ibuf.is_some())) {
            barrier_color(
                d,
                cmd,
                self.display_img.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
            );
            if let Some(ref wbuf) = wire_buf {
                let w_tag = self.profiler.begin_pass(d, cmd, "debug_wire_1x");
                record_debug_wire(
                    d,
                    cmd,
                    &self.wire_pipe,
                    self.display_img.view,
                    self.disp_w,
                    self.disp_h,
                    wbuf.buffer,
                    wire_verts.len() as u32,
                    frame.view_proj_cam_rel,
                );
                self.profiler.end_pass(d, cmd, w_tag);
            }
            if let (Some(vb), Some(ib)) = (ui_vbuf.as_ref(), ui_ibuf.as_ref()) {
                let u_tag = self.profiler.begin_pass(d, cmd, "ui_korean_hud_1x");
                record_ui_overlay(
                    d,
                    cmd,
                    &self.sprite_pipe,
                    self.display_img.view,
                    self.disp_w,
                    self.disp_h,
                    vb.buffer,
                    ib.buffer,
                    ui_indices.len() as u32,
                );
                self.profiler.end_pass(d, cmd, u_tag);
            }
            barrier_color(
                d,
                cmd,
                self.display_img.image,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::AccessFlags2::TRANSFER_READ,
                vk::PipelineStageFlags2::TRANSFER,
            );
        } else {
            barrier_color(
                d,
                cmd,
                self.display_img.image,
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
        if let Some(mut b) = wire_buf {
            b.destroy(d);
        }
        if let Some(mut b) = ui_vbuf {
            b.destroy(d);
        }
        if let Some(mut b) = ui_ibuf {
            b.destroy(d);
        }
        submit.map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let (total_gpu_ms, passes) = self.profiler.resolve(d);
        let mut rgba8 = readback_image_bytes(
            &self.ctx,
            self.display_img.image,
            self.disp_w,
            self.disp_h,
            4,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        )?;
        // `rt0_albedo.a` stores compressed emissive (0 for non-emissive surfaces); force opaque swapchain alpha.
        for px in rgba8.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let (vvl_errors, vvl_warnings) = self.ctx.validation_counts();
        Ok((
            OverlayPassReport {
                internal_width: self.int_w,
                internal_height: self.int_h,
                display_width: self.disp_w,
                display_height: self.disp_h,
                overlay_enabled: draw_overlay,
                debug_wire_vertices: if draw_overlay { wire_verts.len() } else { 0 },
                ui_indices: if draw_overlay { ui_indices.len() } else { 0 },
                total_gpu_ms,
                passes,
                vvl_errors,
                vvl_warnings,
            },
            rgba8,
        ))
    }

    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.ctx.wait_idle();
        let dev = &self.ctx.device;
        if let Some(mut a) = self.atlas_img.take() {
            a.destroy(dev);
        }
        self.wire_pipe.destroy(dev);
        self.sprite_pipe.destroy(dev);
        self.display_img.destroy(dev);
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

impl Drop for NativeOverlayPass {
    fn drop(&mut self) {
        self.shutdown();
    }
}
