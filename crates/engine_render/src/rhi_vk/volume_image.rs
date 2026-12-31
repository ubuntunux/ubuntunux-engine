//! `TYPE_3D` `R16G16B16A16_SFLOAT` GPU volume image helper + diagnostic Z-slice PNG decoder (`Phase 7-D`).

use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::GpuBuffer;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

/// 3D GPU storage/sampled image for Atmosphere Scattering LUT and 3D Froxel Fog.
pub struct GpuImage3D {
    pub image: vk::Image,
    pub memory: vk::DeviceMemory,
    pub view: vk::ImageView,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

impl GpuImage3D {
    #[allow(unsafe_code)]
    pub fn create(
        ctx: &VkContext,
        width: u32,
        height: u32,
        depth: u32,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self, RenderError> {
        Self::create_with_format(
            ctx,
            width,
            height,
            depth,
            vk::Format::R16G16B16A16_SFLOAT,
            usage,
        )
    }

    #[allow(unsafe_code)]
    pub fn create_with_format(
        ctx: &VkContext,
        width: u32,
        height: u32,
        depth: u32,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self, RenderError> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_3D)
            .format(format)
            .extent(vk::Extent3D {
                width: width.max(1),
                height: height.max(1),
                depth: depth.max(1),
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        let image = unsafe { ctx.device.create_image(&info, None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let reqs = unsafe { ctx.device.get_image_memory_requirements(image) };
        let mem_type =
            ctx.find_memory_type(reqs.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        let memory = unsafe {
            ctx.device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(reqs.size)
                    .memory_type_index(mem_type),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        unsafe { ctx.device.bind_image_memory(image, memory, 0) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let view = unsafe {
            ctx.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_3D)
                    .format(format)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    }),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        Ok(Self {
            image,
            memory,
            view,
            width,
            height,
            depth,
        })
    }

    /// Creates a `TYPE_3D` GPU texture and uploads tightly packed mip-0 voxel bytes.
    #[allow(unsafe_code)]
    pub fn upload_bytes(
        ctx: &VkContext,
        width: u32,
        height: u32,
        depth: u32,
        format: vk::Format,
        bytes: &[u8],
    ) -> Result<Self, RenderError> {
        let img = Self::create_with_format(
            ctx,
            width,
            height,
            depth,
            format,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
        )?;
        let mut stage = GpuBuffer::create(
            ctx,
            bytes.len() as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_SRC,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        stage.write_bytes(&ctx.device, bytes)?;
        let res = ctx.submit_one_shot(|d, cmd| {
            cmd_image_barrier2_ex(
                d,
                cmd,
                img.image,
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
                    img.image,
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
                            width: width.max(1),
                            height: height.max(1),
                            depth: depth.max(1),
                        },
                    }],
                );
            }
            cmd_image_barrier2_ex(
                d,
                cmd,
                img.image,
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
        Ok(img)
    }

    /// Reads back a single Z-slice of an `rgba16f` 3D volume as tonemapped RGBA8 pixels.
    #[allow(unsafe_code)]
    pub fn readback_slice_rgba8(
        &self,
        ctx: &VkContext,
        z_slice: u32,
        src_layout: vk::ImageLayout,
        gain: f32,
    ) -> Result<Vec<u8>, RenderError> {
        let z = z_slice.min(self.depth.saturating_sub(1));
        let byte_len = (self.width as u64) * (self.height as u64) * 8;
        let mut buf = GpuBuffer::create(
            ctx,
            byte_len,
            vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        ctx.submit_one_shot(|d, cmd| {
            cmd_image_barrier2_ex(
                d,
                cmd,
                self.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                0,
                1,
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                src_layout,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                vk::AccessFlags2::MEMORY_WRITE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_READ,
            );
            unsafe {
                d.cmd_copy_image_to_buffer(
                    cmd,
                    self.image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    buf.buffer,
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
                        image_offset: vk::Offset3D {
                            x: 0,
                            y: 0,
                            z: z as i32,
                        },
                        image_extent: vk::Extent3D {
                            width: self.width,
                            height: self.height,
                            depth: 1,
                        },
                    }],
                );
            }
            cmd_image_barrier2_ex(
                d,
                cmd,
                self.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                0,
                1,
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                src_layout,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_READ,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
            );
        })?;
        let mut raw = vec![0u8; byte_len as usize];
        buf.read_bytes(&ctx.device, &mut raw)?;
        buf.destroy(&ctx.device);
        Ok(decode_rgba16f_to_srgb_rgba8(&raw, gain))
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, dev: &ash::Device) {
        unsafe {
            if self.view != vk::ImageView::null() {
                dev.destroy_image_view(self.view, None);
                self.view = vk::ImageView::null();
            }
            if self.image != vk::Image::null() {
                dev.destroy_image(self.image, None);
                self.image = vk::Image::null();
            }
            if self.memory != vk::DeviceMemory::null() {
                dev.free_memory(self.memory, None);
                self.memory = vk::DeviceMemory::null();
            }
        }
    }
}

pub(crate) fn f16_to_f32(h: u16) -> f32 {
    let s = ((h >> 15) & 1) as u32;
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x03ff) as u32;
    let bits = if e == 0 {
        if m == 0 {
            s << 31
        } else {
            let mut mm = m;
            let mut ee = -14i32;
            while (mm & 0x0400) == 0 {
                mm <<= 1;
                ee -= 1;
            }
            mm &= 0x03ff;
            (s << 31) | (((ee + 127) as u32) << 23) | (mm << 13)
        }
    } else if e == 31 {
        (s << 31) | (0xff << 23) | (m << 13)
    } else {
        (s << 31) | (((e - 15 + 127) as u32) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}

/// Converts linear HDR `rgba16f` bytes to ACES-tonemapped opaque `rgba8` PNG bytes.
pub(crate) fn decode_rgba16f_to_srgb_rgba8(raw: &[u8], gain: f32) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() / 2);
    for px in raw.chunks_exact(8) {
        let r = f16_to_f32(u16::from_le_bytes([px[0], px[1]])).max(0.0) * gain;
        let g = f16_to_f32(u16::from_le_bytes([px[2], px[3]])).max(0.0) * gain;
        let b = f16_to_f32(u16::from_le_bytes([px[4], px[5]])).max(0.0) * gain;
        for c in [r, g, b] {
            let m = ((c * (2.51 * c + 0.03)) / (c * (2.43 * c + 0.59) + 0.14)).clamp(0.0, 1.0);
            out.push((m.powf(1.0 / 2.2) * 255.0).clamp(0.0, 255.0) as u8);
        }
        out.push(255);
    }
    out
}
