//! Command-buffer recording for `OceanIfftPass` (`H0` -> dispersion -> 2D Stockham IFFT -> water draw).

use crate::rhi_vk::arena::GeometryArena;
use crate::rhi_vk::bindless::{GlobalBindlessTable, as_pod_bytes};
use crate::rhi_vk::ocean_pass::{OCEAN_FFT_SIZE, OCEAN_PATCH_SIZE_M, OceanIfftPass};
use crate::rhi_vk::ocean_water_pipe::img_barrier;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

impl OceanIfftPass {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn record_simulate_ifft(
        &mut self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        time_sec: f32,
        wind_speed: f32,
        wind_dir: [f32; 2],
        choppiness: f32,
        rain_intensity: f32,
    ) {
        let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
        let wr = vk::AccessFlags2::SHADER_WRITE;
        let rd = vk::AccessFlags2::SHADER_READ;
        let wind_key = (
            wind_speed.to_bits(),
            wind_dir[0].to_bits(),
            wind_dir[1].to_bits(),
        );
        if self.last_wind_key != Some(wind_key) {
            img_barrier(
                d,
                cmd,
                self.h0_img.image,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                comp,
                wr,
            );
            let h0_pc = [
                OCEAN_FFT_SIZE.to_le_bytes(),
                OCEAN_PATCH_SIZE_M.to_le_bytes(),
                wind_speed.max(1.0).to_le_bytes(),
                0.0045_f32.to_le_bytes(),
                wind_dir[0].to_le_bytes(),
                wind_dir[1].to_le_bytes(),
                0.0_f32.to_le_bytes(),
                0.0_f32.to_le_bytes(),
            ]
            .concat();
            self.h0_stage
                .dispatch(d, cmd, &h0_pc, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE);
            img_barrier(
                d,
                cmd,
                self.h0_img.image,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                comp,
                rd,
            );
            self.last_wind_key = Some(wind_key);
        }

        for img in &self.spec_imgs {
            img_barrier(
                d,
                cmd,
                img.image,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                comp,
                wr,
            );
        }
        let t_pc: [u32; 4] = [
            OCEAN_FFT_SIZE,
            OCEAN_PATCH_SIZE_M.to_bits(),
            time_sec.to_bits(),
            choppiness.to_bits(),
        ];
        unsafe {
            d.cmd_bind_pipeline(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.time_stage.pipeline,
            );
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.time_stage.pipe_layout,
                0,
                &[self.time_stage.desc_set],
                &[],
            );
            d.cmd_push_constants(
                cmd,
                self.time_stage.pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                as_pod_bytes(&t_pc),
            );
            d.cmd_dispatch(
                cmd,
                OCEAN_FFT_SIZE.div_ceil(16),
                OCEAN_FFT_SIZE.div_ceil(16),
                1,
            );
        }
        for img in &self.spec_imgs {
            img_barrier(
                d,
                cmd,
                img.image,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                comp,
                rd,
            );
        }

        for ch in 0..3 {
            img_barrier(
                d,
                cmd,
                self.tmp_img.image,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                comp,
                wr,
            );
            let x_pc = [0u32, 0, 0, 0];
            unsafe {
                d.cmd_bind_pipeline(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    self.ifft_x_stages[ch].pipeline,
                );
                d.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    self.ifft_x_stages[ch].pipe_layout,
                    0,
                    &[self.ifft_x_stages[ch].desc_set],
                    &[],
                );
                d.cmd_push_constants(
                    cmd,
                    self.ifft_x_stages[ch].pipe_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    as_pod_bytes(&x_pc),
                );
                d.cmd_dispatch(cmd, 1, OCEAN_FFT_SIZE, 1);
            }
            img_barrier(
                d,
                cmd,
                self.tmp_img.image,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                comp,
                rd,
            );
            img_barrier(
                d,
                cmd,
                self.out_imgs[ch].image,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                comp,
                wr,
            );
            let y_pc = [1u32, 0, 0, 0];
            unsafe {
                d.cmd_bind_pipeline(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    self.ifft_y_stages[ch].pipeline,
                );
                d.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    self.ifft_y_stages[ch].pipe_layout,
                    0,
                    &[self.ifft_y_stages[ch].desc_set],
                    &[],
                );
                d.cmd_push_constants(
                    cmd,
                    self.ifft_y_stages[ch].pipe_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    as_pod_bytes(&y_pc),
                );
                d.cmd_dispatch(cmd, OCEAN_FFT_SIZE, 1, 1);
            }
            img_barrier(
                d,
                cmd,
                self.out_imgs[ch].image,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                comp,
                rd,
            );
        }

        for img in [self.disp_foam.image, self.normal_var.image] {
            img_barrier(
                d,
                cmd,
                img,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                comp,
                wr,
            );
        }
        let a_pc: [u32; 4] = [
            OCEAN_FFT_SIZE,
            time_sec.to_bits(),
            choppiness.to_bits(),
            rain_intensity.to_bits(),
        ];
        unsafe {
            d.cmd_bind_pipeline(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.assemble_stage.pipeline,
            );
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.assemble_stage.pipe_layout,
                0,
                &[self.assemble_stage.desc_set],
                &[],
            );
            d.cmd_push_constants(
                cmd,
                self.assemble_stage.pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                as_pod_bytes(&a_pc),
            );
            d.cmd_dispatch(
                cmd,
                OCEAN_FFT_SIZE.div_ceil(16),
                OCEAN_FFT_SIZE.div_ceil(16),
                1,
            );
        }
        for img in [self.disp_foam.image, self.normal_var.image] {
            img_barrier(
                d,
                cmd,
                img,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                comp,
                rd,
            );
        }
    }

    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn record_render_water(
        &self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        lit_image: vk::Image,
        lit_view: vk::ImageView,
        depth_image: vk::Image,
        depth_view: vk::ImageView,
        w: u32,
        h: u32,
        bindless: &GlobalBindlessTable,
        arena: &GeometryArena,
        water_indirect_buf: vk::Buffer,
        water_cmd_offset: u32,
        water_draw_count: u32,
    ) {
        if water_draw_count == 0 {
            return;
        }
        let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
        let xfer = vk::PipelineStageFlags2::TRANSFER;
        let gfx = vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT;
        let depth_st = vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
            | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS;

        img_barrier(
            d,
            cmd,
            lit_image,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            xfer,
            vk::AccessFlags2::TRANSFER_READ,
        );
        img_barrier(
            d,
            cmd,
            self.opaque_copy.image,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            xfer,
            vk::AccessFlags2::TRANSFER_WRITE,
        );
        let sub = vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        };
        unsafe {
            d.cmd_copy_image(
                cmd,
                lit_image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                self.opaque_copy.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[vk::ImageCopy {
                    src_subresource: sub,
                    src_offset: vk::Offset3D::default(),
                    dst_subresource: sub,
                    dst_offset: vk::Offset3D::default(),
                    extent: vk::Extent3D {
                        width: w,
                        height: h,
                        depth: 1,
                    },
                }],
            );
        }
        img_barrier(
            d,
            cmd,
            self.opaque_copy.image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::PipelineStageFlags2::FRAGMENT_SHADER,
            vk::AccessFlags2::SHADER_READ,
        );
        img_barrier(
            d,
            cmd,
            lit_image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            gfx,
            vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
        );
        cmd_image_barrier2_ex(
            d,
            cmd,
            depth_image,
            vk::ImageAspectFlags::DEPTH,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL,
            comp,
            vk::AccessFlags2::SHADER_READ,
            depth_st,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ,
        );

        let ext = vk::Extent2D {
            width: w,
            height: h,
        };
        let c_att = [vk::RenderingAttachmentInfo::default()
            .image_view(lit_view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let d_att = vk::RenderingAttachmentInfo::default()
            .image_view(depth_view)
            .image_layout(vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::NONE);
        let ri = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent: ext,
            })
            .layer_count(1)
            .color_attachments(&c_att)
            .depth_attachment(&d_att);
        let stride = std::mem::size_of::<vk::DrawIndexedIndirectCommand>() as u64;
        unsafe {
            d.cmd_begin_rendering(cmd, &ri);
            d.cmd_set_viewport(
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
            d.cmd_set_scissor(
                cmd,
                0,
                &[vk::Rect2D {
                    offset: vk::Offset2D::default(),
                    extent: ext,
                }],
            );
            d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.water_pipe);
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.water_pipe_layout,
                0,
                &[bindless.descriptor_set, self.water_set],
                &[],
            );
            d.cmd_bind_vertex_buffers(cmd, 0, &[arena.vertex_buffer.buffer], &[0]);
            d.cmd_bind_index_buffer(cmd, arena.index_buffer.buffer, 0, vk::IndexType::UINT32);
            d.cmd_draw_indexed_indirect(
                cmd,
                water_indirect_buf,
                (water_cmd_offset as u64) * stride,
                water_draw_count,
                stride as u32,
            );
            d.cmd_end_rendering(cmd);
        }

        img_barrier(
            d,
            cmd,
            lit_image,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            comp,
            vk::AccessFlags2::SHADER_READ,
        );
        cmd_image_barrier2_ex(
            d,
            cmd,
            depth_image,
            vk::ImageAspectFlags::DEPTH,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            depth_st,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ,
            comp,
            vk::AccessFlags2::SHADER_READ,
        );
    }
}
