//! Vulkan format/usage mapping and transient aliasing spec builder for `VkRenderGraphRuntime`.

use crate::render_graph::{CompiledRenderGraph, RgFormat, RgResourceId, RgUsage, RgViewDim};
use crate::rhi_vk::allocator::AliasedImageSpec;
use ash::vk;
use std::collections::BTreeMap;

pub(crate) fn to_rg_vk_format(fmt: RgFormat) -> vk::Format {
    match fmt {
        RgFormat::Rgba8Srgb => vk::Format::R8G8B8A8_SRGB,
        RgFormat::Rgba8Unorm | RgFormat::Buffer => vk::Format::R8G8B8A8_UNORM,
        RgFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
        RgFormat::Rg16Float => vk::Format::R16G16_SFLOAT,
        RgFormat::R32Float => vk::Format::R32_SFLOAT,
        RgFormat::D32Sfloat => vk::Format::D32_SFLOAT,
    }
}

pub(crate) fn usage_to_vk(
    usage: RgUsage,
) -> (vk::PipelineStageFlags2, vk::AccessFlags2, vk::ImageLayout) {
    match usage {
        RgUsage::ReadSampled => (
            vk::PipelineStageFlags2::FRAGMENT_SHADER | vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        ),
        RgUsage::ReadStorage => (
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ,
            vk::ImageLayout::GENERAL,
        ),
        RgUsage::WriteColor => (
            vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
            vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        ),
        RgUsage::WriteDepth => (
            vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
                | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
            vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
        ),
        RgUsage::WriteStorage => (
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_WRITE,
            vk::ImageLayout::GENERAL,
        ),
        RgUsage::IndirectArgs => (
            vk::PipelineStageFlags2::DRAW_INDIRECT,
            vk::AccessFlags2::INDIRECT_COMMAND_READ,
            vk::ImageLayout::GENERAL,
        ),
        RgUsage::TransferSrc | RgUsage::BlitSrc => (
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_READ,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        ),
        RgUsage::TransferDst | RgUsage::BlitDst => (
            vk::PipelineStageFlags2::TRANSFER,
            vk::AccessFlags2::TRANSFER_WRITE,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        ),
        RgUsage::Present => (
            vk::PipelineStageFlags2::BOTTOM_OF_PIPE,
            vk::AccessFlags2::NONE,
            vk::ImageLayout::PRESENT_SRC_KHR,
        ),
    }
}

pub(crate) fn build_transient_image_specs(compiled: &CompiledRenderGraph) -> Vec<AliasedImageSpec> {
    let mut first_pass: BTreeMap<RgResourceId, usize> = BTreeMap::new();
    let mut last_pass: BTreeMap<RgResourceId, usize> = BTreeMap::new();
    for plan in &compiled.pass_plans {
        for acc in &plan.accesses {
            first_pass.entry(acc.resource).or_insert(plan.pass_index);
            last_pass.insert(acc.resource, plan.pass_index);
        }
    }
    let mut specs = Vec::new();
    for res in &compiled.resources {
        if !res.transient || res.kind.is_buffer() {
            continue;
        }
        let (Some(&fp), Some(&lp)) = (first_pass.get(&res.id), last_pass.get(&res.id)) else {
            continue;
        };
        let (format, aspect, usage) = match res.name.as_str() {
            "internal_color" => (
                vk::Format::R8G8B8A8_SRGB,
                vk::ImageAspectFlags::COLOR,
                vk::ImageUsageFlags::COLOR_ATTACHMENT
                    | vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::SAMPLED,
            ),
            "internal_depth" => (
                vk::Format::D32_SFLOAT,
                vk::ImageAspectFlags::DEPTH,
                vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT | vk::ImageUsageFlags::SAMPLED,
            ),
            "internal_postfx_src" => (
                vk::Format::R8G8B8A8_UNORM,
                vk::ImageAspectFlags::COLOR,
                vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::STORAGE,
            ),
            "internal_postfx_dst" | "aov_display_buffer" => (
                vk::Format::R8G8B8A8_UNORM,
                vk::ImageAspectFlags::COLOR,
                vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
            ),
            _ => (
                to_rg_vk_format(res.format),
                if res.format == RgFormat::D32Sfloat {
                    vk::ImageAspectFlags::DEPTH
                } else {
                    vk::ImageAspectFlags::COLOR
                },
                vk::ImageUsageFlags::STORAGE
                    | vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::TRANSFER_DST
                    | vk::ImageUsageFlags::SAMPLED,
            ),
        };
        let view_type = match res.view_dim {
            RgViewDim::D2 => vk::ImageViewType::TYPE_2D,
            RgViewDim::D2Array => vk::ImageViewType::TYPE_2D_ARRAY,
            RgViewDim::D3 => vk::ImageViewType::TYPE_3D,
            RgViewDim::Cube => vk::ImageViewType::CUBE,
        };
        specs.push(AliasedImageSpec {
            name: res.name.clone(),
            width: res.width,
            height: res.height,
            depth_or_layers: res.depth_or_layers,
            mip_levels: res.mip_levels,
            image_type: if res.view_dim == RgViewDim::D3 {
                vk::ImageType::TYPE_3D
            } else {
                vk::ImageType::TYPE_2D
            },
            view_type,
            format,
            usage,
            aspect,
            first_pass: fp,
            last_pass: lp,
        });
    }
    specs
}
