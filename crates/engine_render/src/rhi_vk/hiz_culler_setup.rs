//! Setup helpers (descriptor layouts, pools, mip views, initial clear) for `HiZCullerUltra`.

use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::GpuImage;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

#[allow(unsafe_code)]
pub(crate) fn create_hiz_mip_views(
    dev: &ash::Device,
    img: &GpuImage,
    mip_levels: u32,
) -> Result<(Vec<vk::ImageView>, vk::Sampler), RenderError> {
    let mut views = Vec::with_capacity(mip_levels as usize);
    for m in 0..mip_levels {
        let v = unsafe {
            dev.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(img.image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(vk::Format::R32_SFLOAT)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: m,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    }),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        views.push(v);
    }
    let sampler = unsafe {
        dev.create_sampler(
            &vk::SamplerCreateInfo::default()
                .mag_filter(vk::Filter::NEAREST)
                .min_filter(vk::Filter::NEAREST)
                .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                .max_lod((mip_levels - 1) as f32)
                .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    Ok((views, sampler))
}

#[allow(unsafe_code)]
pub(crate) fn make_desc_set_pool(
    dev: &ash::Device,
    spec: &[(u32, vk::DescriptorType)],
    set_count: u32,
) -> Result<
    (
        vk::DescriptorSetLayout,
        vk::DescriptorPool,
        Vec<vk::DescriptorSet>,
    ),
    RenderError,
> {
    let bindings: Vec<_> = spec
        .iter()
        .map(|&(b, ty)| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(b)
                .descriptor_type(ty)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
        })
        .collect();
    let set_layout = unsafe {
        dev.create_descriptor_set_layout(
            &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let mut sizes = Vec::with_capacity(spec.len());
    for &(_, ty) in spec {
        sizes.push(vk::DescriptorPoolSize {
            ty,
            descriptor_count: set_count,
        });
    }
    let pool = unsafe {
        dev.create_descriptor_pool(
            &vk::DescriptorPoolCreateInfo::default()
                .max_sets(set_count)
                .pool_sizes(&sizes),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let layouts = vec![set_layout; set_count as usize];
    let sets = unsafe {
        dev.allocate_descriptor_sets(
            &vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(pool)
                .set_layouts(&layouts),
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    Ok((set_layout, pool, sets))
}

#[allow(unsafe_code)]
pub(crate) fn clear_hiz_pyramid_once(
    ctx: &VkContext,
    hiz_image: vk::Image,
    mip_levels: u32,
) -> Result<(), RenderError> {
    ctx.submit_one_shot(|d, cmd| {
        cmd_image_barrier2_ex(
            d,
            cmd,
            hiz_image,
            vk::ImageAspectFlags::COLOR,
            0,
            mip_levels,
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
            d.cmd_clear_color_image(
                cmd,
                hiz_image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &vk::ClearColorValue { float32: [0.0; 4] },
                &[vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: mip_levels,
                    base_array_layer: 0,
                    layer_count: 1,
                }],
            );
        }
        cmd_image_barrier2_ex(
            d,
            cmd,
            hiz_image,
            vk::ImageAspectFlags::COLOR,
            0,
            mip_levels,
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
    })
}
