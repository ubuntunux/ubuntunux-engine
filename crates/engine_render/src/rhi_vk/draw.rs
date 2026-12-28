use crate::capture::{compute_camera_relative_matrices, encode_rgba8_png, project_entity_bboxes};
use crate::rg_executor::execute_compiled_graph;
use crate::rhi::{MaterialParams, OffscreenFrameResult, RenderError, WindowFrameMetrics};
use crate::rhi_vk::pipeline::{CameraUniformData, DrawPushConstants};
use crate::rhi_vk::renderer::VkRenderer;
use crate::rhi_vk::rg_backend::VkRgSink;
use crate::rhi_vk::swapchain::MAX_FRAMES_IN_FLIGHT;
use ash::vk;
use core_math::safe_normalize;
use core_schema::{OffscreenRenderTelemetry, RenderFramePacket};
use std::collections::BTreeMap;

impl VkRenderer {
    #[allow(unsafe_code)]
    pub fn render_offscreen(
        &mut self,
        packet: &RenderFramePacket,
    ) -> Result<OffscreenFrameResult, RenderError> {
        let (_rgba, result) = self.render_offscreen_rgba(packet)?;
        Ok(result)
    }

    #[allow(unsafe_code)]
    pub fn render_offscreen_rgba(
        &mut self,
        packet: &RenderFramePacket,
    ) -> Result<(Vec<u8>, OffscreenFrameResult), RenderError> {
        self.execute_offscreen_frame(packet, self.postfx.is_some())
    }

    #[allow(unsafe_code)]
    pub fn render_offscreen_lookdev(
        &mut self,
        packet: &RenderFramePacket,
    ) -> Result<(Vec<u8>, OffscreenFrameResult), RenderError> {
        self.execute_offscreen_frame(packet, self.postfx.is_some())
    }

    /// Unified offscreen frame path powered by the executable `RenderGraph`.
    #[allow(unsafe_code)]
    pub(crate) fn execute_offscreen_frame(
        &mut self,
        packet: &RenderFramePacket,
        enable_lookdev: bool,
    ) -> Result<(Vec<u8>, OffscreenFrameResult), RenderError> {
        let width = self.offscreen.width;
        let height = self.offscreen.height;
        let enable_aov = self.aov_config.enabled && self.aov_pass.is_some();
        self.rg_runtime.ensure_compiled(
            &self.ctx,
            &mut self.vram_pool,
            self.dual_res,
            enable_lookdev,
            enable_aov,
            true,
        )?;
        let (iw, ih) = self.dual_res.internal_extent();
        self.update_camera_ubo(packet, iw, ih)?;

        let alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.ctx.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let cmd = unsafe { self.ctx.device.allocate_command_buffers(&alloc) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?[0];
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        unsafe {
            self.ctx
                .device
                .begin_command_buffer(cmd, &begin)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            self.profiler.reset_for_frame(&self.ctx.device, cmd);
        }

        let mut draw_count = 0usize;
        let mut triangle_count = 0u64;
        let rg_stats = if let Some(fg) = self.full_gfx.as_mut() {
            let out = crate::rhi_vk::full_gfx_types::FullGfxOutput::OffscreenReadback {
                readback_buffer: self.offscreen.readback.buffer,
            };
            let res = fg.record_frame(&self.ctx, cmd, &mut self.profiler, packet, out);
            match res {
                Ok((dc, tc)) => {
                    draw_count = dc;
                    triangle_count = tc;
                    Ok(self.last_rg_stats.clone())
                }
                Err(err) => Err(err),
            }
        } else {
            let compiled = self
                .rg_runtime
                .compiled
                .as_ref()
                .expect("compiled by ensure_compiled");
            let mut sink = VkRgSink {
                device: &self.ctx.device,
                cmd,
                profiler: &mut self.profiler,
                current_pass_handle: None,
                compiled,
                transient_pool: &self.rg_runtime.transient_pool,
                display_image: self.offscreen.color.image,
                display_extent: (width, height),
                internal_extent: (iw, ih),
                readback_buffer: Some(self.offscreen.readback.buffer),
                postfx: if enable_lookdev {
                    self.postfx.as_ref()
                } else {
                    None
                },
                aov_pass: if enable_aov {
                    self.aov_pass.as_ref()
                } else {
                    None
                },
                aov_cfg: &self.aov_config,
                layouts: BTreeMap::new(),
                record_scene: |cb, cv, dv, w, h, pkt| {
                    let (dc, tc) = record_scene_draws(
                        &self.ctx.device,
                        self.pipeline.pipeline,
                        self.pipeline.pipeline_layout,
                        &self.fallback_mesh,
                        self.fallback_set,
                        &self.meshes,
                        &self.materials,
                        self.clear_color,
                        cb,
                        cv,
                        dv,
                        w,
                        h,
                        pkt,
                    );
                    draw_count += dc;
                    triangle_count += tc;
                },
            };
            execute_compiled_graph(&self.rg_runtime.graph, compiled, packet, &mut sink)
        };

        unsafe {
            self.ctx
                .device
                .end_command_buffer(cmd)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        }
        let stats = match rg_stats {
            Ok(mut s) => {
                s.transient_unaliased_bytes = self.rg_runtime.transient_pool.unaliased_bytes;
                s.transient_aliased_bytes = self.rg_runtime.transient_pool.aliased_bytes;
                s.transient_saved_bytes = self.rg_runtime.transient_pool.saved_bytes();
                s
            }
            Err(err) => {
                unsafe {
                    self.ctx
                        .device
                        .free_command_buffers(self.ctx.command_pool, &[cmd]);
                }
                return Err(err);
            }
        };

        let fence = unsafe {
            self.ctx
                .device
                .create_fence(&vk::FenceCreateInfo::default(), None)
        }
        .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let cmds = [cmd];
        let submit = vk::SubmitInfo::default().command_buffers(&cmds);
        let submit_res = unsafe {
            self.ctx
                .device
                .queue_submit(self.ctx.graphics_queue, &[submit], fence)
                .and_then(|_| self.ctx.device.wait_for_fences(&[fence], true, u64::MAX))
        };
        unsafe {
            self.ctx.device.destroy_fence(fence, None);
            self.ctx
                .device
                .free_command_buffers(self.ctx.command_pool, &cmds);
        }
        submit_res.map_err(|err| RenderError::Vulkan(err.to_string()))?;

        self.last_rg_stats = stats;
        let (total_gpu_ms, passes) = self.profiler.resolve(&self.ctx.device);
        let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
        self.offscreen
            .readback
            .read_bytes(&self.ctx.device, &mut rgba)?;
        let png_bytes = encode_rgba8_png(&rgba, width, height)?;
        let entity_bboxes = project_entity_bboxes(packet, width, height);
        let (validation_error_count, validation_warning_count) = self.ctx.validation_counts();

        Ok((
            rgba,
            OffscreenFrameResult {
                png_bytes,
                telemetry: OffscreenRenderTelemetry {
                    width,
                    height,
                    device_name: self.ctx.device_name.clone(),
                    validation_enabled: self.ctx.validation_enabled,
                    validation_error_count,
                    validation_warning_count,
                    total_gpu_ms,
                    passes,
                    draw_count,
                    triangle_count,
                    entity_bboxes,
                },
            },
        ))
    }

    /// Unified windowed swapchain frame path powered by the same executable `RenderGraph`.
    #[allow(unsafe_code)]
    pub fn render_to_window(
        &mut self,
        packet: &RenderFramePacket,
    ) -> Result<WindowFrameMetrics, RenderError> {
        let Some(sc) = self.swapchain.as_ref() else {
            return Err(RenderError::NoSwapchain);
        };
        let frame_idx = sc.frame_cursor;
        let fence = sc.in_flight_fences[frame_idx];
        let image_available = sc.image_available_semaphores[frame_idx];
        let cmd = sc.command_buffers[frame_idx];
        let extent = sc.extent;

        unsafe {
            self.ctx
                .device
                .wait_for_fences(&[fence], true, u64::MAX)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        }
        let gpu_ms = if let Some(sc) = self.swapchain.as_mut()
            && sc.has_submitted[frame_idx]
        {
            sc.has_submitted[frame_idx] = false;
            sc.profilers[frame_idx].resolve(&self.ctx.device).0
        } else {
            0.0
        };

        let enable_lookdev = self.postfx.is_some();
        let enable_aov = self.aov_config.enabled && self.aov_pass.is_some();
        self.rg_runtime.ensure_compiled(
            &self.ctx,
            &mut self.vram_pool,
            self.dual_res,
            enable_lookdev,
            enable_aov,
            false,
        )?;

        let sc = self.swapchain.as_ref().unwrap();
        let acquire_res = unsafe {
            sc.swapchain_loader.acquire_next_image(
                sc.swapchain,
                u64::MAX,
                image_available,
                vk::Fence::null(),
            )
        };
        let (image_index, suboptimal) = match acquire_res {
            Ok(pair) => pair,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => return Err(RenderError::SwapchainOutOfDate),
            Err(err) => return Err(RenderError::Vulkan(err.to_string())),
        };
        let target_image = sc.images[image_index as usize];
        let target_format = sc.format;
        let render_finished = sc.render_finished_semaphores[image_index as usize];
        if self.full_gfx.is_some() {
            // `FullGraphicsRuntime` owns shared frame UBOs/render targets; wait on both fences before overwriting.
            unsafe {
                self.ctx
                    .device
                    .wait_for_fences(&sc.in_flight_fences, true, u64::MAX)
                    .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            }
        }

        unsafe {
            self.ctx
                .device
                .reset_fences(&[fence])
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            self.ctx
                .device
                .reset_command_buffer(cmd, vk::CommandBufferResetFlags::empty())
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        }
        let (iw, ih) = self.dual_res.internal_extent();
        self.update_camera_ubo(packet, iw, ih)?;

        let mut draw_count = 0usize;
        let mut triangle_count = 0u64;
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe {
            self.ctx
                .device
                .begin_command_buffer(cmd, &begin)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        }
        let stats = if let Some(fg) = self.full_gfx.as_mut() {
            let sc_mut = self.swapchain.as_mut().unwrap();
            sc_mut.profilers[frame_idx].reset_for_frame(&self.ctx.device, cmd);
            let out = crate::rhi_vk::full_gfx_types::FullGfxOutput::SwapchainPresent {
                image: target_image,
                format: target_format,
            };
            let (dc, tc) = fg.record_frame(
                &self.ctx,
                cmd,
                &mut sc_mut.profilers[frame_idx],
                packet,
                out,
            )?;
            draw_count = dc;
            triangle_count = tc;
            self.last_rg_stats.clone()
        } else {
            let sc_mut = self.swapchain.as_mut().unwrap();
            sc_mut.profilers[frame_idx].reset_for_frame(&self.ctx.device, cmd);
            let compiled = self
                .rg_runtime
                .compiled
                .as_ref()
                .expect("compiled by ensure_compiled");
            let mut sink = VkRgSink {
                device: &self.ctx.device,
                cmd,
                profiler: &mut sc_mut.profilers[frame_idx],
                current_pass_handle: None,
                compiled,
                transient_pool: &self.rg_runtime.transient_pool,
                display_image: target_image,
                display_extent: (extent.width, extent.height),
                internal_extent: (iw, ih),
                readback_buffer: None,
                postfx: if enable_lookdev {
                    self.postfx.as_ref()
                } else {
                    None
                },
                aov_pass: if enable_aov {
                    self.aov_pass.as_ref()
                } else {
                    None
                },
                aov_cfg: &self.aov_config,
                layouts: BTreeMap::new(),
                record_scene: |cb, cv, dv, w, h, pkt| {
                    let (dc, tc) = record_scene_draws(
                        &self.ctx.device,
                        self.pipeline.pipeline,
                        self.pipeline.pipeline_layout,
                        &self.fallback_mesh,
                        self.fallback_set,
                        &self.meshes,
                        &self.materials,
                        self.clear_color,
                        cb,
                        cv,
                        dv,
                        w,
                        h,
                        pkt,
                    );
                    draw_count += dc;
                    triangle_count += tc;
                },
            };
            let mut s =
                execute_compiled_graph(&self.rg_runtime.graph, compiled, packet, &mut sink)?;
            s.transient_unaliased_bytes = self.rg_runtime.transient_pool.unaliased_bytes;
            s.transient_aliased_bytes = self.rg_runtime.transient_pool.aliased_bytes;
            s.transient_saved_bytes = self.rg_runtime.transient_pool.saved_bytes();
            s
        };
        unsafe {
            self.ctx
                .device
                .end_command_buffer(cmd)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        }
        self.last_rg_stats = stats;

        let wait_sems = [image_available];
        let wait_stages = [vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT];
        let sig_sems = [render_finished];
        let cmds = [cmd];
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(&wait_sems)
            .wait_dst_stage_mask(&wait_stages)
            .command_buffers(&cmds)
            .signal_semaphores(&sig_sems);
        unsafe {
            self.ctx
                .device
                .queue_submit(self.ctx.graphics_queue, &[submit], fence)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        }

        let sc = self.swapchain.as_mut().unwrap();
        sc.has_submitted[frame_idx] = true;
        let swapchains = [sc.swapchain];
        let indices = [image_index];
        let present = vk::PresentInfoKHR::default()
            .wait_semaphores(&sig_sems)
            .swapchains(&swapchains)
            .image_indices(&indices);
        let present_res = unsafe {
            sc.swapchain_loader
                .queue_present(self.ctx.graphics_queue, &present)
        };
        sc.frame_cursor = (frame_idx + 1) % MAX_FRAMES_IN_FLIGHT;
        let resized_needed = match present_res {
            Ok(sub) => sub || suboptimal,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => true,
            Err(err) => return Err(RenderError::Vulkan(err.to_string())),
        };
        let (validation_error_count, validation_warning_count) = self.ctx.validation_counts();

        Ok(WindowFrameMetrics {
            gpu_ms,
            draw_count,
            triangle_count,
            validation_error_count,
            validation_warning_count,
            resized_needed,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn update_camera_ubo(
        &self,
        packet: &RenderFramePacket,
        width: u32,
        height: u32,
    ) -> Result<(), RenderError> {
        let aspect = (width.max(1) as f32) / (height.max(1) as f32);
        let (view, view_proj) = compute_camera_relative_matrices(&packet.camera, Some(aspect));
        let sun = safe_normalize(&packet.environment.sun_direction);
        let ubo = CameraUniformData {
            view_proj_cam_rel: crate::rhi_vk::full_gfx_types::mat4_to_cols(&view_proj),
            view_cam_rel: crate::rhi_vk::full_gfx_types::mat4_to_cols(&view),
            sun_dir_intensity: [sun.x, sun.y, sun.z, packet.environment.sun_intensity],
            camera_world_pos_pad: [
                packet.camera.position.x,
                packet.camera.position.y,
                packet.camera.position.z,
                0.0,
            ],
        };
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&ubo as *const CameraUniformData) as *const u8,
                std::mem::size_of::<CameraUniformData>(),
            )
        };
        self.camera_ubo.write_bytes(&self.ctx.device, bytes)
    }
}

#[allow(unsafe_code, clippy::too_many_arguments)]
fn record_scene_draws(
    device: &ash::Device,
    pipeline: vk::Pipeline,
    pipeline_layout: vk::PipelineLayout,
    fallback_mesh: &crate::rhi_vk::resources::GpuMesh,
    fallback_set: vk::DescriptorSet,
    meshes: &BTreeMap<core_ids::AssetGuid, crate::rhi_vk::resources::GpuMesh>,
    materials: &BTreeMap<core_ids::AssetGuid, crate::rhi_vk::renderer::RegisteredMaterial>,
    clear_color: [f32; 4],
    cmd: vk::CommandBuffer,
    color_view: vk::ImageView,
    depth_view: vk::ImageView,
    width: u32,
    height: u32,
    packet: &RenderFramePacket,
) -> (usize, u64) {
    let color_att = [vk::RenderingAttachmentInfo::default()
        .image_view(color_view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            color: vk::ClearColorValue {
                float32: clear_color,
            },
        })];
    let depth_att = [vk::RenderingAttachmentInfo::default()
        .image_view(depth_view)
        .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 0.0,
                stencil: 0,
            },
        })];
    let render_info = vk::RenderingInfo::default()
        .render_area(vk::Rect2D {
            offset: vk::Offset2D { x: 0, y: 0 },
            extent: vk::Extent2D { width, height },
        })
        .layer_count(1)
        .color_attachments(&color_att)
        .depth_attachment(&depth_att[0]);
    let viewport = [vk::Viewport {
        x: 0.0,
        y: 0.0,
        width: width as f32,
        height: height as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    }];
    let scissor = [vk::Rect2D {
        offset: vk::Offset2D { x: 0, y: 0 },
        extent: vk::Extent2D { width, height },
    }];

    let mut draw_count = 0usize;
    let mut triangle_count = 0u64;
    unsafe {
        device.cmd_begin_rendering(cmd, &render_info);
        device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
        device.cmd_set_viewport(cmd, 0, &viewport);
        device.cmd_set_scissor(cmd, 0, &scissor);

        for draw in packet
            .opaque_draws
            .iter()
            .chain(packet.transparent_draws.iter())
        {
            let gpu_mesh = meshes.get(&draw.mesh).unwrap_or(fallback_mesh);
            let (params, desc_set, has_tex) = if let Some(mat) = materials.get(&draw.material) {
                (
                    mat.params,
                    mat.descriptor_set,
                    if mat.texture.is_some() { 1.0 } else { 0.0 },
                )
            } else {
                (MaterialParams::default(), fallback_set, 0.0)
            };
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                pipeline_layout,
                0,
                &[desc_set],
                &[],
            );
            let pc = DrawPushConstants {
                camera_relative_model: draw.camera_relative_matrix,
                base_color_factor: params.base_color_factor,
                pbr_params: [
                    params.roughness,
                    params.metallic,
                    params.ambient_strength,
                    has_tex,
                ],
            };
            let pc_bytes = std::slice::from_raw_parts(
                (&pc as *const DrawPushConstants) as *const u8,
                std::mem::size_of::<DrawPushConstants>(),
            );
            device.cmd_push_constants(
                cmd,
                pipeline_layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                pc_bytes,
            );
            device.cmd_bind_vertex_buffers(cmd, 0, &[gpu_mesh.vertex_buffer.buffer], &[0]);
            device.cmd_bind_index_buffer(
                cmd,
                gpu_mesh.index_buffer.buffer,
                0,
                vk::IndexType::UINT32,
            );
            device.cmd_draw_indexed(cmd, gpu_mesh.index_count, 1, 0, 0, 0);
            draw_count += 1;
            triangle_count += u64::from(gpu_mesh.index_count / 3);
        }
        device.cmd_end_rendering(cmd);
    }
    (draw_count, triangle_count)
}
