//! 6-layer `CUBE_COMPATIBLE` GPU image with dual `CUBE` and `TYPE_2D_ARRAY(6)` views (`Phase 7-C`).

use crate::rhi::RenderError;
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::GpuBuffer;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

/// 6-layer `CUBE_COMPATIBLE` image exposing both cube and 2D-array views (optionally mipmapped).
pub struct CubeImage {
    pub image: vk::Image,
    pub memory: vk::DeviceMemory,
    pub cube_view: vk::ImageView,
    pub array_view: vk::ImageView,
    pub mip_array_views: Vec<vk::ImageView>,
    pub mip_levels: u32,
    pub size: u32,
}

impl CubeImage {
    #[allow(unsafe_code)]
    pub fn create(
        ctx: &VkContext,
        size: u32,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self, RenderError> {
        Self::create_mipmapped(ctx, size, 1, usage)
    }

    #[allow(unsafe_code)]
    pub fn create_mipmapped(
        ctx: &VkContext,
        size: u32,
        mip_levels: u32,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self, RenderError> {
        let mip_levels = mip_levels.max(1);
        let info = vk::ImageCreateInfo::default()
            .flags(vk::ImageCreateFlags::CUBE_COMPATIBLE)
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R16G16B16A16_SFLOAT)
            .extent(vk::Extent3D {
                width: size,
                height: size,
                depth: 1,
            })
            .mip_levels(mip_levels)
            .array_layers(6)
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

        let range = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: mip_levels,
            base_array_layer: 0,
            layer_count: 6,
        };
        let cube_view = unsafe {
            ctx.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::CUBE)
                    .format(vk::Format::R16G16B16A16_SFLOAT)
                    .subresource_range(range),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let mip0_range = vk::ImageSubresourceRange {
            level_count: 1,
            ..range
        };
        let array_view = unsafe {
            ctx.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D_ARRAY)
                    .format(vk::Format::R16G16B16A16_SFLOAT)
                    .subresource_range(mip0_range),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let mut mip_array_views = Vec::with_capacity(mip_levels as usize);
        for m in 0..mip_levels {
            let v = unsafe {
                ctx.device.create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D_ARRAY)
                        .format(vk::Format::R16G16B16A16_SFLOAT)
                        .subresource_range(vk::ImageSubresourceRange {
                            base_mip_level: m,
                            level_count: 1,
                            ..range
                        }),
                    None,
                )
            }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
            mip_array_views.push(v);
        }

        Ok(Self {
            image,
            memory,
            cube_view,
            array_view,
            mip_array_views,
            mip_levels,
            size,
        })
    }

    #[allow(unsafe_code)]
    pub fn upload_procedural_sky(
        &self,
        ctx: &VkContext,
        twilight: bool,
    ) -> Result<(), RenderError> {
        let s = self.size as usize;
        let mut pixels = Vec::with_capacity(s * s * 6 * 4);
        for face in 0..6 {
            for y in 0..s {
                for x in 0..s {
                    let u = ((x as f32 + 0.5) / s as f32) * 2.0 - 1.0;
                    let v = ((y as f32 + 0.5) / s as f32) * 2.0 - 1.0;
                    let d = face_uv_to_dir(face, u, v);
                    let up = d[1].clamp(-1.0, 1.0);
                    let rgb = if twilight {
                        let horizon = (1.0 - up.abs()).powf(2.6);
                        if up < 0.0 {
                            [0.06, 0.05, 0.08]
                        } else {
                            [
                                0.08 + horizon * 0.85,
                                0.12 + horizon * 0.34,
                                0.28 + horizon * 0.14,
                            ]
                        }
                    } else {
                        let t = up.max(0.0);
                        let sun_dot = (d[0] * 0.45 + d[1] * 0.78 + d[2] * 0.42).max(0.0);
                        let glow = sun_dot.powf(16.0) * 1.1;
                        if up < 0.0 {
                            [0.16, 0.15, 0.14]
                        } else {
                            [
                                0.48 * (1.0 - t) + 0.18 * t + glow,
                                0.62 * (1.0 - t) + 0.38 * t + glow * 0.9,
                                0.78 * (1.0 - t) + 0.85 * t + glow * 0.7,
                            ]
                        }
                    };
                    pixels.extend_from_slice(&[
                        f32_to_f16(rgb[0]),
                        f32_to_f16(rgb[1]),
                        f32_to_f16(rgb[2]),
                        f32_to_f16(1.0),
                    ]);
                }
            }
        }
        let bytes = as_pod_bytes(&pixels);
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
                self.image,
                vk::ImageAspectFlags::COLOR,
                0,
                1,
                0,
                6,
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_WRITE,
            );
            let face_bytes = (s * s * 8) as u64;
            let regions: Vec<_> = (0..6u32)
                .map(|face| vk::BufferImageCopy {
                    buffer_offset: face as u64 * face_bytes,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: face,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D {
                        width: self.size,
                        height: self.size,
                        depth: 1,
                    },
                })
                .collect();
            unsafe {
                d.cmd_copy_buffer_to_image(
                    cmd,
                    stage.buffer,
                    self.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &regions,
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
                6,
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
        res
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, device: &ash::Device) {
        unsafe {
            for v in self.mip_array_views.drain(..) {
                device.destroy_image_view(v, None);
            }
            if self.array_view != vk::ImageView::null() {
                device.destroy_image_view(self.array_view, None);
                self.array_view = vk::ImageView::null();
            }
            if self.cube_view != vk::ImageView::null() {
                device.destroy_image_view(self.cube_view, None);
                self.cube_view = vk::ImageView::null();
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

fn face_uv_to_dir(face: usize, u: f32, v: f32) -> [f32; 3] {
    let raw = match face {
        0 => [1.0, -v, -u],
        1 => [-1.0, -v, u],
        2 => [u, 1.0, v],
        3 => [u, -1.0, -v],
        4 => [u, -v, 1.0],
        _ => [-u, -v, -1.0],
    };
    let len = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2])
        .sqrt()
        .max(1e-6);
    [raw[0] / len, raw[1] / len, raw[2] / len]
}

fn f32_to_f16(val: f32) -> u16 {
    let bits = val.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mant = bits & 0x007f_ffff;
    if exp <= 0 {
        sign
    } else if exp >= 31 {
        sign | 0x7c00
    } else {
        sign | ((exp as u16) << 10) | ((mant >> 13) as u16)
    }
}
