//! Complete Phase 7-B GPU-Driven 4-MRT G-Buffer + `Hi-Z` Indirect Draw runner.

use crate::capture::encode_rgba8_png;
use crate::rhi::{CpuMeshData, CpuTextureData, RenderError, ShaderBinaryPair};
use crate::rhi_vk::arena::{GeometryArena, MeshArenaSlice};
use crate::rhi_vk::bindless::{
    GBufferPushConstants, GlobalBindlessTable, GlobalFrameUniform, InstanceDataGpu,
    MaterialDataGpu, as_pod_bytes,
};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::gbuffer_targets::{
    GBufferPipeline, GBufferTargets, decode_r32f_to_rgba8, decode_velocity_rg16f_to_rgba8,
    readback_image_bytes,
};
use crate::rhi_vk::indirect::HiZIndirectCuller;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::GpuImage;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use core_schema::GpuPassTimingReport;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GBufferFrameReport {
    pub width: u32,
    pub height: u32,
    pub total_instances: u32,
    pub visible_instances: u32,
    pub indirect_draw_calls: u32,
    pub used_indirect_count: bool,
    pub bindless_enabled: bool,
    pub non_zero_velocity_pixels: usize,
    pub max_velocity_magnitude: f32,
    pub total_gpu_ms: f64,
    pub passes: Vec<GpuPassTimingReport>,
    pub vvl_errors: u32,
    pub vvl_warnings: u32,
}

/// Complete self-contained Phase 7-B GPU-Driven 4-MRT G-Buffer + Hi-Z Indirect runner.
pub struct GBufferIndirectPass {
    pub ctx: VkContext,
    pub profiler: VkGpuProfiler,
    pub bindless: GlobalBindlessTable,
    pub arena: GeometryArena,
    pub culler: HiZIndirectCuller,
    pub targets: GBufferTargets,
    pub standard_pipe: GBufferPipeline,
    pub foliage_pipe: Option<GBufferPipeline>,
    textures: Vec<GpuImage>,
    shut_down: bool,
}

impl GBufferIndirectPass {
    #[allow(clippy::too_many_arguments)]
    pub fn new_headless(
        width: u32,
        height: u32,
        max_instances: usize,
        max_materials: usize,
        standard_shaders: &ShaderBinaryPair,
        foliage_shaders: Option<&ShaderBinaryPair>,
        minz_spv: &[u32],
        minz_entry: &str,
        cull_spv: &[u32],
        cull_entry: &str,
    ) -> Result<Self, RenderError> {
        let ctx = VkContext::new("ubuntunux-gbuffer-7b", true, true, &[], false)?;
        let profiler = VkGpuProfiler::new(
            &ctx.device,
            ctx.timestamp_period_ns,
            ctx.timestamp_valid_bits,
            16,
        );
        let bindless = GlobalBindlessTable::create(&ctx, max_instances, max_materials, 256)?;
        let arena = GeometryArena::create(&ctx, 131_072, 262_144)?;
        let culler = HiZIndirectCuller::create(
            &ctx,
            width,
            height,
            max_instances,
            minz_spv,
            minz_entry,
            cull_spv,
            cull_entry,
        )?;
        let targets = GBufferTargets::create(&ctx, width, height)?;
        let standard_pipe =
            GBufferPipeline::create(&ctx.device, bindless.set_layout, standard_shaders)?;
        let foliage_pipe = match foliage_shaders {
            Some(sh) => Some(GBufferPipeline::create(
                &ctx.device,
                bindless.set_layout,
                sh,
            )?),
            None => None,
        };
        Ok(Self {
            ctx,
            profiler,
            bindless,
            arena,
            culler,
            targets,
            standard_pipe,
            foliage_pipe,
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

    /// Runs Hi-Z Cull -> 1 Indirect Draw into 4-MRT G-Buffer -> Hi-Z Build, returning telemetry & AOV PNGs.
    #[allow(unsafe_code, clippy::too_many_arguments, clippy::type_complexity)]
    pub fn execute_and_capture_aovs(
        &mut self,
        frame: &GlobalFrameUniform,
        instances: &[InstanceDataGpu],
        materials: &[MaterialDataGpu],
        frustum_planes: [[f32; 4]; 6],
        near_plane: f32,
        frame_index: u32,
        foliage_wind_pass: Option<(MeshArenaSlice, u32)>,
    ) -> Result<(GBufferFrameReport, Vec<(String, Vec<u8>)>), RenderError> {
        let identity_mat = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        self.bindless.upload_frame_data(
            &self.ctx,
            frame,
            instances,
            materials,
            &[identity_mat],
            &[identity_mat],
        )?;

        let (w, h) = (self.targets.width, self.targets.height);
        let inst_count = instances.len() as u32;
        let pc = GBufferPushConstants {
            archetype_flags: 0,
            frame_index,
            dither_override: 0.0,
            pad: 0.0,
        };

        let cmd = unsafe {
            self.ctx.device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(self.ctx.command_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];

        unsafe {
            let dev = &self.ctx.device;
            dev.begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
            self.profiler.reset_for_frame(dev, cmd);

            let p1 = self.profiler.begin_pass(dev, cmd, "hiz_cull_compute");
            self.culler.record_cull_instances(
                dev,
                cmd,
                self.bindless.instance_ssbo.buffer,
                inst_count,
                frustum_planes,
                near_plane,
                false,
            );
            self.profiler.end_pass(dev, cmd, p1);

            let p2 = self.profiler.begin_pass(dev, cmd, "gbuffer_4mrt_indirect");
            for img in [
                self.targets.rt0_albedo.image,
                self.targets.rt1_material.image,
                self.targets.rt2_normal.image,
                self.targets.rt3_velocity.image,
            ] {
                cmd_image_barrier2_ex(
                    dev,
                    cmd,
                    img,
                    vk::ImageAspectFlags::COLOR,
                    0,
                    1,
                    0,
                    1,
                    vk::QUEUE_FAMILY_IGNORED,
                    vk::QUEUE_FAMILY_IGNORED,
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    vk::PipelineStageFlags2::TOP_OF_PIPE,
                    vk::AccessFlags2::NONE,
                    vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                    vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                );
            }
            cmd_image_barrier2_ex(
                dev,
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

            let color_atts = [
                rt_clear_att(self.targets.rt0_albedo.view, [0.05, 0.08, 0.13, 0.0]),
                rt_clear_att(self.targets.rt1_material.view, [0.0, 0.0, 0.5, 0.5]),
                rt_clear_att(self.targets.rt2_normal.view, [0.5, 1.0, 0.5, 0.0]),
                rt_clear_att(self.targets.rt3_velocity.view, [0.0, 0.0, 0.0, 0.0]),
            ];
            let depth_att = vk::RenderingAttachmentInfo::default()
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
            let r_info = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D::default(),
                    extent: vk::Extent2D {
                        width: w,
                        height: h,
                    },
                })
                .layer_count(1)
                .color_attachments(&color_atts)
                .depth_attachment(&depth_att);

            dev.cmd_begin_rendering(cmd, &r_info);
            dev.cmd_set_viewport(
                cmd,
                0,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: w as f32,
                    height: h as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            dev.cmd_set_scissor(
                cmd,
                0,
                &[vk::Rect2D {
                    offset: vk::Offset2D::default(),
                    extent: vk::Extent2D {
                        width: w,
                        height: h,
                    },
                }],
            );
            dev.cmd_bind_pipeline(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.standard_pipe.pipeline,
            );
            dev.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.standard_pipe.pipeline_layout,
                0,
                &[self.bindless.descriptor_set],
                &[],
            );
            dev.cmd_push_constants(
                cmd,
                self.standard_pipe.pipeline_layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                as_pod_bytes(std::slice::from_ref(&pc)),
            );
            dev.cmd_bind_vertex_buffers(cmd, 0, &[self.arena.vertex_buffer.buffer], &[0]);
            dev.cmd_bind_index_buffer(
                cmd,
                self.arena.index_buffer.buffer,
                0,
                vk::IndexType::UINT32,
            );
            self.culler.record_indirect_draw(dev, cmd, inst_count);

            if let (Some(fol_pipe), Some((fol_slice, fol_inst_idx))) =
                (self.foliage_pipe.as_ref(), foliage_wind_pass)
            {
                dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, fol_pipe.pipeline);
                dev.cmd_draw_indexed(
                    cmd,
                    fol_slice.index_count,
                    1,
                    fol_slice.first_index,
                    fol_slice.vertex_offset,
                    fol_inst_idx,
                );
            }
            dev.cmd_end_rendering(cmd);
            self.profiler.end_pass(dev, cmd, p2);

            let p3 = self.profiler.begin_pass(dev, cmd, "generate_min_z_compute");
            cmd_image_barrier2_ex(
                dev,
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
            self.culler
                .record_build_hiz(dev, cmd, self.targets.depth.view, w, h);
            self.profiler.end_pass(dev, cmd, p3);
            dev.end_command_buffer(cmd)
                .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        }

        submit_and_wait(&self.ctx, cmd)?;
        let (total_gpu_ms, passes) = self.profiler.resolve(&self.ctx.device);
        let visible_instances = self.culler.read_visible_count(&self.ctx.device)?;

        let mut rt0_rgba = readback_image_bytes(
            &self.ctx,
            self.targets.rt0_albedo.image,
            w,
            h,
            4,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        )?;
        let rt1_rgba = readback_image_bytes(
            &self.ctx,
            self.targets.rt1_material.image,
            w,
            h,
            4,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        )?;
        let mut rt2_rgba = readback_image_bytes(
            &self.ctx,
            self.targets.rt2_normal.image,
            w,
            h,
            4,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        )?;
        // Force opaque alpha for diagnostic PNG visualization (raw GPU alpha holds emissive / shading ID).
        for px in rt0_rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
        for px in rt2_rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let rt3_raw = readback_image_bytes(
            &self.ctx,
            self.targets.rt3_velocity.image,
            w,
            h,
            4,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        )?;
        let (vel_rgba, non_zero_velocity_pixels, max_velocity_magnitude) =
            decode_velocity_rg16f_to_rgba8(&rt3_raw);

        let (hw, hh) = (
            self.culler.hiz_pyramid.width,
            self.culler.hiz_pyramid.height,
        );
        let hiz_raw = readback_image_bytes(
            &self.ctx,
            self.culler.hiz_pyramid.image,
            hw,
            hh,
            4,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        )?;
        let hiz_rgba = decode_r32f_to_rgba8(&hiz_raw);

        let (vvl_errors, vvl_warnings) = self.ctx.validation_counts();
        let report = GBufferFrameReport {
            width: w,
            height: h,
            total_instances: inst_count,
            visible_instances,
            indirect_draw_calls: 1,
            used_indirect_count: self.culler.draw_indirect_count_supported,
            bindless_enabled: self.ctx.bindless_supported,
            non_zero_velocity_pixels,
            max_velocity_magnitude,
            total_gpu_ms,
            passes,
            vvl_errors,
            vvl_warnings,
        };
        let aovs = vec![
            (
                "gbuf_albedo.png".to_owned(),
                encode_rgba8_png(&rt0_rgba, w, h)?,
            ),
            (
                "gbuf_material.png".to_owned(),
                encode_rgba8_png(&rt1_rgba, w, h)?,
            ),
            (
                "gbuf_normal.png".to_owned(),
                encode_rgba8_png(&rt2_rgba, w, h)?,
            ),
            (
                "gbuf_velocity.png".to_owned(),
                encode_rgba8_png(&vel_rgba, w, h)?,
            ),
            (
                "hiz_mip0.png".to_owned(),
                encode_rgba8_png(&hiz_rgba, hw, hh)?,
            ),
        ];
        Ok((report, aovs))
    }

    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.ctx.wait_idle();
        if let Some(mut fp) = self.foliage_pipe.take() {
            fp.destroy(&self.ctx.device);
        }
        self.standard_pipe.destroy(&self.ctx.device);
        self.targets.destroy(&self.ctx.device);
        self.culler.destroy(&self.ctx.device);
        self.arena.destroy(&self.ctx.device);
        for mut tex in std::mem::take(&mut self.textures) {
            tex.destroy(&self.ctx.device);
        }
        self.bindless.destroy(&self.ctx.device);
        self.profiler.destroy(&self.ctx.device);
        self.ctx.destroy();
    }
}

impl Drop for GBufferIndirectPass {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn rt_clear_att(view: vk::ImageView, rgba: [f32; 4]) -> vk::RenderingAttachmentInfo<'static> {
    vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            color: vk::ClearColorValue { float32: rgba },
        })
}

#[allow(unsafe_code)]
fn submit_and_wait(ctx: &VkContext, cmd: vk::CommandBuffer) -> Result<(), RenderError> {
    let fence = unsafe {
        ctx.device
            .create_fence(&vk::FenceCreateInfo::default(), None)
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let res = unsafe {
        ctx.device
            .queue_submit(
                ctx.graphics_queue,
                &[vk::SubmitInfo::default().command_buffers(&[cmd])],
                fence,
            )
            .and_then(|_| ctx.device.wait_for_fences(&[fence], true, u64::MAX))
    };
    unsafe {
        ctx.device.destroy_fence(fence, None);
        ctx.device.free_command_buffers(ctx.command_pool, &[cmd]);
    }
    res.map_err(|e| RenderError::Vulkan(e.to_string()))
}
