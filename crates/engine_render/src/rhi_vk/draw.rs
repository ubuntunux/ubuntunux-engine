use crate::capture::{compute_camera_relative_matrices, encode_rgba8_png, project_entity_bboxes};
use crate::rhi::{MaterialParams, OffscreenFrameResult, RenderError, WindowFrameMetrics};
use crate::rhi_vk::context::cmd_image_barrier2;
use crate::rhi_vk::pipeline::{CameraUniformData, DrawPushConstants};
use crate::rhi_vk::renderer::VkRenderer;
use crate::rhi_vk::swapchain::MAX_FRAMES_IN_FLIGHT;
use ash::vk;
use core_math::safe_normalize;
use core_schema::{OffscreenRenderTelemetry, RenderFramePacket};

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
        let width = self.offscreen.width;
        let height = self.offscreen.height;
        self.update_camera_ubo(packet, width, height)?;

        let alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.ctx.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let cmd = unsafe { self.ctx.device.allocate_command_buffers(&alloc) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?[0];
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

        let (draw_count, triangle_count) = unsafe {
            self.ctx
                .device
                .begin_command_buffer(cmd, &begin)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            self.profiler.reset_for_frame(&self.ctx.device, cmd);
            let pass_handle = self
                .profiler
                .begin_pass(&self.ctx.device, cmd, "static_pbr_pass");

            cmd_image_barrier2(
                &self.ctx.device,
                cmd,
                self.offscreen.color.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            );
            cmd_image_barrier2(
                &self.ctx.device,
                cmd,
                self.offscreen.depth.image,
                vk::ImageAspectFlags::DEPTH,
                0,
                1,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                    | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
                vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
            );

            let counts = self.record_scene_pass(
                cmd,
                self.offscreen.color.view,
                self.offscreen.depth.view,
                width,
                height,
                packet,
            );

            cmd_image_barrier2(
                &self.ctx.device,
                cmd,
                self.offscreen.color.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_READ,
            );
            let copy = [vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                image_extent: vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
            }];
            self.ctx.device.cmd_copy_image_to_buffer(
                cmd,
                self.offscreen.color.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                self.offscreen.readback.buffer,
                &copy,
            );

            self.profiler.end_pass(&self.ctx.device, cmd, pass_handle);
            self.ctx
                .device
                .end_command_buffer(cmd)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            counts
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
        // Resolve the GPU timestamp recorded during this frame slot's previous submission.
        let gpu_ms = if let Some(sc) = self.swapchain.as_mut()
            && sc.has_submitted[frame_idx]
        {
            sc.has_submitted[frame_idx] = false;
            sc.profilers[frame_idx].resolve(&self.ctx.device).0
        } else {
            0.0
        };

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
        let target_view = sc.image_views[image_index as usize];
        let depth_image = sc.depth.image;
        let depth_view = sc.depth.view;
        let render_finished = sc.render_finished_semaphores[image_index as usize];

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
        self.update_camera_ubo(packet, extent.width, extent.height)?;

        let (draw_count, triangle_count) = unsafe {
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            self.ctx
                .device
                .begin_command_buffer(cmd, &begin)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            let pass_handle = if let Some(sc) = self.swapchain.as_mut() {
                sc.profilers[frame_idx].reset_for_frame(&self.ctx.device, cmd);
                sc.profilers[frame_idx].begin_pass(&self.ctx.device, cmd, "static_pbr_pass")
            } else {
                None
            };
            cmd_image_barrier2(
                &self.ctx.device,
                cmd,
                target_image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            );
            cmd_image_barrier2(
                &self.ctx.device,
                cmd,
                depth_image,
                vk::ImageAspectFlags::DEPTH,
                0,
                1,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                    | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
                vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
            );
            let counts = self.record_scene_pass(
                cmd,
                target_view,
                depth_view,
                extent.width,
                extent.height,
                packet,
            );
            cmd_image_barrier2(
                &self.ctx.device,
                cmd,
                target_image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::PRESENT_SRC_KHR,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags2::BOTTOM_OF_PIPE,
                vk::AccessFlags2::NONE,
            );
            if let Some(sc) = self.swapchain.as_ref() {
                sc.profilers[frame_idx].end_pass(&self.ctx.device, cmd, pass_handle);
            }
            self.ctx
                .device
                .end_command_buffer(cmd)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            counts
        };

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
    pub(crate) fn record_scene_pass(
        &self,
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
                    float32: self.clear_color,
                },
            })];
        let depth_att = [vk::RenderingAttachmentInfo::default()
            .image_view(depth_view)
            .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue {
                    depth: 0.0, // Reversed-Z far clear value.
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
        // SAFETY: Valid dynamic rendering attachments and bound pipeline resources.
        unsafe {
            self.ctx.device.cmd_begin_rendering(cmd, &render_info);
            self.ctx.device.cmd_bind_pipeline(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline.pipeline,
            );
            self.ctx.device.cmd_set_viewport(cmd, 0, &viewport);
            self.ctx.device.cmd_set_scissor(cmd, 0, &scissor);

            for draw in packet
                .opaque_draws
                .iter()
                .chain(packet.transparent_draws.iter())
            {
                let gpu_mesh = self.meshes.get(&draw.mesh).unwrap_or(&self.fallback_mesh);
                let (params, desc_set, has_tex) =
                    if let Some(mat) = self.materials.get(&draw.material) {
                        (
                            mat.params,
                            mat.descriptor_set,
                            if mat.texture.is_some() { 1.0 } else { 0.0 },
                        )
                    } else {
                        (MaterialParams::default(), self.fallback_set, 0.0)
                    };

                self.ctx.device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.pipeline.pipeline_layout,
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
                self.ctx.device.cmd_push_constants(
                    cmd,
                    self.pipeline.pipeline_layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    pc_bytes,
                );
                self.ctx.device.cmd_bind_vertex_buffers(
                    cmd,
                    0,
                    &[gpu_mesh.vertex_buffer.buffer],
                    &[0],
                );
                self.ctx.device.cmd_bind_index_buffer(
                    cmd,
                    gpu_mesh.index_buffer.buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.ctx
                    .device
                    .cmd_draw_indexed(cmd, gpu_mesh.index_count, 1, 0, 0, 0);
                draw_count += 1;
                triangle_count += u64::from(gpu_mesh.index_count / 3);
            }
            self.ctx.device.cmd_end_rendering(cmd);
        }
        (draw_count, triangle_count)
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
            view_proj_cam_rel: mat4_to_cols(&view_proj),
            view_cam_rel: mat4_to_cols(&view),
            sun_dir_intensity: [sun.x, sun.y, sun.z, packet.environment.sun_intensity],
            camera_world_pos_pad: [
                packet.camera.position.x,
                packet.camera.position.y,
                packet.camera.position.z,
                0.0,
            ],
        };
        // SAFETY: `CameraUniformData` is `Copy` repr(C) POD bytes.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&ubo as *const CameraUniformData) as *const u8,
                std::mem::size_of::<CameraUniformData>(),
            )
        };
        self.camera_ubo.write_bytes(&self.ctx.device, bytes)
    }
}

fn mat4_to_cols(m: &nalgebra::Matrix4<f32>) -> [[f32; 4]; 4] {
    [
        [m.m11, m.m21, m.m31, m.m41],
        [m.m12, m.m22, m.m32, m.m42],
        [m.m13, m.m23, m.m33, m.m43],
        [m.m14, m.m24, m.m34, m.m44],
    ]
}
