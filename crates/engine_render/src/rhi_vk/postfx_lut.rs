//! Sampler and `32³` 3D color-grading LUT upload helpers for Phase 7-E Post-FX.

use crate::passes::{ColorGradeLutPreset, build_color_grade_lut32_rgba16f};
use crate::rhi::RenderError;
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::GpuBuffer;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use crate::rhi_vk::volume_image::GpuImage3D;
use ash::vk;

#[allow(unsafe_code)]
pub(crate) fn make_postfx_sampler(
    dev: &ash::Device,
    filter: vk::Filter,
) -> Result<vk::Sampler, RenderError> {
    unsafe {
        dev.create_sampler(
            &vk::SamplerCreateInfo::default()
                .mag_filter(filter)
                .min_filter(filter)
                .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))
}

#[allow(unsafe_code)]
pub(crate) fn upload_lut32(
    ctx: &VkContext,
    preset: ColorGradeLutPreset,
) -> Result<GpuImage3D, RenderError> {
    let lut = GpuImage3D::create(
        ctx,
        32,
        32,
        32,
        vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
    )?;
    let data = build_color_grade_lut32_rgba16f(preset);
    let bytes = as_pod_bytes(&data);
    let mut stage = GpuBuffer::create(
        ctx,
        bytes.len() as u64,
        vk::BufferUsageFlags::TRANSFER_SRC,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
    )?;
    stage.write_bytes(&ctx.device, bytes)?;
    let res = ctx.submit_one_shot(|d, cmd| {
        cmd_image_barrier2_ex(
            d,
            cmd,
            lut.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::PipelineStageFlags2::TOP_OF_PIPE,
            vk::AccessFlags2::NONE,
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
        );
        unsafe {
            d.cmd_copy_buffer_to_image(
                cmd,
                stage.buffer,
                lut.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D {
                        width: 32,
                        height: 32,
                        depth: 32,
                    },
                }],
            );
        }
        cmd_image_barrier2_ex(
            d,
            cmd,
            lut.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
        );
    });
    stage.destroy(&ctx.device);
    res?;
    Ok(lut)
}
