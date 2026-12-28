//! Owned `2D`/`2DArray`/`3D`/`Cube` GPU images and procedural demo AOV targets (`Phase 7-A`).

use crate::passes::{AovTargetInfo, AovViewType};
use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::GpuBuffer;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

pub(crate) struct OwnedAovImage {
    pub(crate) image: vk::Image,
    pub(crate) memory: vk::DeviceMemory,
    pub(crate) view: vk::ImageView,
    pub(crate) info: AovTargetInfo,
}

impl OwnedAovImage {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create_and_upload(
        ctx: &VkContext,
        name: &str,
        view_type: AovViewType,
        width: u32,
        height: u32,
        depth_or_layers: u32,
        rgba_bytes: &[u8],
    ) -> Result<Self, RenderError> {
        let (image_type, vk_view_type, extent, array_layers, flags) = match view_type {
            AovViewType::Texture2D => (
                vk::ImageType::TYPE_2D,
                vk::ImageViewType::TYPE_2D,
                vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
                1,
                vk::ImageCreateFlags::empty(),
            ),
            AovViewType::Texture2DArray => (
                vk::ImageType::TYPE_2D,
                vk::ImageViewType::TYPE_2D_ARRAY,
                vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
                depth_or_layers.max(1),
                vk::ImageCreateFlags::empty(),
            ),
            AovViewType::Texture3D => (
                vk::ImageType::TYPE_3D,
                vk::ImageViewType::TYPE_3D,
                vk::Extent3D {
                    width,
                    height,
                    depth: depth_or_layers.max(1),
                },
                1,
                vk::ImageCreateFlags::empty(),
            ),
            AovViewType::TextureCube => (
                vk::ImageType::TYPE_2D,
                vk::ImageViewType::CUBE,
                vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                },
                6,
                vk::ImageCreateFlags::CUBE_COMPATIBLE,
            ),
        };

        let create_info = vk::ImageCreateInfo::default()
            .flags(flags)
            .image_type(image_type)
            .format(vk::Format::R8G8B8A8_UNORM)
            .extent(extent)
            .mip_levels(1)
            .array_layers(array_layers)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        let image = unsafe { ctx.device.create_image(&create_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let reqs = unsafe { ctx.device.get_image_memory_requirements(image) };
        let mem_type =
            ctx.find_memory_type(reqs.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(reqs.size)
            .memory_type_index(mem_type);
        let memory = unsafe { ctx.device.allocate_memory(&alloc, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        unsafe { ctx.device.bind_image_memory(image, memory, 0) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk_view_type)
            .format(vk::Format::R8G8B8A8_UNORM)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: array_layers,
            });
        let view = unsafe { ctx.device.create_image_view(&view_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;

        let host_props =
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let mut stage = GpuBuffer::create(
            ctx,
            rgba_bytes.len() as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_SRC,
            host_props,
        )?;
        stage.write_bytes(&ctx.device, rgba_bytes)?;

        let copy_region = [vk::BufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: array_layers,
            },
            image_offset: vk::Offset3D::default(),
            image_extent: extent,
        }];
        let upload_res = ctx.submit_one_shot(|device, cmd| {
            cmd_image_barrier2_ex(
                device,
                cmd,
                image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                0,
                array_layers,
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
                device.cmd_copy_buffer_to_image(
                    cmd,
                    stage.buffer,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &copy_region,
                );
            }
            cmd_image_barrier2_ex(
                device,
                cmd,
                image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                0,
                array_layers,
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
        upload_res?;

        Ok(Self {
            image,
            memory,
            view,
            info: AovTargetInfo {
                name: name.to_owned(),
                view_type,
                width,
                height,
                depth_or_layers: if view_type == AovViewType::TextureCube {
                    6
                } else {
                    depth_or_layers.max(1)
                },
                mip_levels: 1,
            },
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, device: &ash::Device) {
        unsafe {
            if self.view != vk::ImageView::null() {
                device.destroy_image_view(self.view, None);
                self.view = vk::ImageView::null();
            }
            if self.image != vk::Image::null() {
                device.destroy_image(self.image, None);
                self.image = vk::Image::null();
            }
            if self.memory != vk::DeviceMemory::null() {
                device.free_memory(self.memory, None);
                self.memory = vk::DeviceMemory::null();
            }
        }
    }
}

pub(crate) fn build_demo_aov_images(
    ctx: &VkContext,
) -> Result<Vec<(String, OwnedAovImage)>, RenderError> {
    // 2DArray: 4 cascade layers (32x32).
    let mut arr_bytes = Vec::with_capacity(32 * 32 * 4 * 4);
    for (r, g, b) in [
        (240.0, 90.0, 70.0),
        (90.0, 225.0, 110.0),
        (75.0, 150.0, 245.0),
        (240.0, 210.0, 80.0),
    ] {
        for y in 0..32u32 {
            for x in 0..32u32 {
                let fx = x as f32 / 31.0;
                let fy = y as f32 / 31.0;
                let ring = (((fx - 0.5).powi(2) + (fy - 0.5).powi(2)).sqrt() * 2.2).clamp(0.0, 1.0);
                arr_bytes.push((r * (0.35 + 0.65 * (1.0 - ring))) as u8);
                arr_bytes.push((g * (0.35 + 0.65 * fx)) as u8);
                arr_bytes.push((b * (0.35 + 0.65 * fy)) as u8);
                arr_bytes.push(255);
            }
        }
    }
    let arr = OwnedAovImage::create_and_upload(
        ctx,
        "aov_demo_2d_array",
        AovViewType::Texture2DArray,
        32,
        32,
        4,
        &arr_bytes,
    )?;

    // 3D Volume: 16x16x8 froxel slices.
    let mut vol_bytes = Vec::with_capacity(16 * 16 * 8 * 4);
    for z in 0..8u32 {
        let fz = z as f32 / 7.0;
        for y in 0..16u32 {
            let fy = y as f32 / 15.0;
            for x in 0..16u32 {
                let fx = x as f32 / 15.0;
                vol_bytes.push(((0.15 + 0.85 * fz) * 255.0) as u8);
                vol_bytes.push(((0.20 + 0.70 * (1.0 - fy)) * 255.0) as u8);
                vol_bytes.push(((0.35 + 0.60 * fx * (1.0 - 0.5 * fz)) * 255.0) as u8);
                vol_bytes.push(255);
            }
        }
    }
    let vol = OwnedAovImage::create_and_upload(
        ctx,
        "aov_demo_3d_froxel",
        AovViewType::Texture3D,
        16,
        16,
        8,
        &vol_bytes,
    )?;

    // Cube: 6 faces (16x16) stylized IBL directions.
    let mut cube_bytes = Vec::with_capacity(16 * 16 * 6 * 4);
    for (r, g, b) in [
        (235.0, 120.0, 80.0),
        (85.0, 130.0, 220.0),
        (110.0, 195.0, 255.0),
        (95.0, 75.0, 55.0),
        (250.0, 220.0, 120.0),
        (105.0, 95.0, 185.0),
    ] {
        for y in 0..16u32 {
            for x in 0..16u32 {
                let fx = x as f32 / 15.0;
                let fy = y as f32 / 15.0;
                let border = if x == 0 || y == 0 || x == 15 || y == 15 {
                    0.45
                } else {
                    1.0
                };
                cube_bytes.push((r * (0.65 + 0.35 * fx) * border) as u8);
                cube_bytes.push((g * (0.65 + 0.35 * (1.0 - fy)) * border) as u8);
                cube_bytes.push((b * border) as u8);
                cube_bytes.push(255);
            }
        }
    }
    let cube = OwnedAovImage::create_and_upload(
        ctx,
        "aov_demo_cube_ibl",
        AovViewType::TextureCube,
        16,
        16,
        6,
        &cube_bytes,
    )?;

    Ok(vec![
        ("aov_demo_2d_array".to_owned(), arr),
        ("aov_demo_3d_froxel".to_owned(), vol),
        ("aov_demo_cube_ibl".to_owned(), cube),
    ])
}
