use crate::rhi::{CpuMeshData, CpuTextureData, RenderError, TextureFormat};
use crate::rhi_vk::context::{VkContext, cmd_image_barrier2};
use ash::vk;
use core_math::Aabb;
use std::ptr;

pub struct GpuBuffer {
    pub buffer: vk::Buffer,
    pub memory: vk::DeviceMemory,
    #[allow(dead_code)]
    pub size: vk::DeviceSize,
}

impl GpuBuffer {
    #[allow(unsafe_code)]
    pub fn create(
        ctx: &VkContext,
        size: vk::DeviceSize,
        usage: vk::BufferUsageFlags,
        properties: vk::MemoryPropertyFlags,
    ) -> Result<Self, RenderError> {
        let info = vk::BufferCreateInfo::default()
            .size(size.max(4))
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: Valid device and create info.
        let buffer = unsafe { ctx.device.create_buffer(&info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let reqs = unsafe { ctx.device.get_buffer_memory_requirements(buffer) };
        let mem_type = ctx.find_memory_type(reqs.memory_type_bits, properties)?;
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(reqs.size)
            .memory_type_index(mem_type);
        let memory = match unsafe { ctx.device.allocate_memory(&alloc, None) } {
            Ok(m) => m,
            Err(err) => {
                unsafe { ctx.device.destroy_buffer(buffer, None) };
                return Err(RenderError::Vulkan(err.to_string()));
            }
        };
        if let Err(err) = unsafe { ctx.device.bind_buffer_memory(buffer, memory, 0) } {
            unsafe {
                ctx.device.destroy_buffer(buffer, None);
                ctx.device.free_memory(memory, None);
            }
            return Err(RenderError::Vulkan(err.to_string()));
        }
        Ok(Self {
            buffer,
            memory,
            size,
        })
    }

    #[allow(unsafe_code)]
    pub fn write_bytes(&self, device: &ash::Device, bytes: &[u8]) -> Result<(), RenderError> {
        self.write_bytes_at_offset(device, 0, bytes)
    }

    #[allow(unsafe_code)]
    pub fn write_bytes_at_offset(
        &self,
        device: &ash::Device,
        offset: vk::DeviceSize,
        bytes: &[u8],
    ) -> Result<(), RenderError> {
        if bytes.is_empty() {
            return Ok(());
        }
        // SAFETY: Caller ensures this buffer is host-visible and large enough for offset + len.
        unsafe {
            let mapped = device
                .map_memory(
                    self.memory,
                    offset,
                    bytes.len() as vk::DeviceSize,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            ptr::copy_nonoverlapping(bytes.as_ptr(), mapped as *mut u8, bytes.len());
            device.unmap_memory(self.memory);
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    pub fn read_bytes(&self, device: &ash::Device, out: &mut [u8]) -> Result<(), RenderError> {
        // SAFETY: Caller ensures buffer is host-visible and completed on GPU.
        unsafe {
            let mapped = device
                .map_memory(
                    self.memory,
                    0,
                    out.len() as vk::DeviceSize,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            ptr::copy_nonoverlapping(mapped as *const u8, out.as_mut_ptr(), out.len());
            device.unmap_memory(self.memory);
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, device: &ash::Device) {
        if self.buffer != vk::Buffer::null() {
            // SAFETY: Device is idle before destruction.
            unsafe { device.destroy_buffer(self.buffer, None) };
            self.buffer = vk::Buffer::null();
        }
        if self.memory != vk::DeviceMemory::null() {
            unsafe { device.free_memory(self.memory, None) };
            self.memory = vk::DeviceMemory::null();
        }
    }
}

pub struct GpuMesh {
    pub vertex_buffer: GpuBuffer,
    pub index_buffer: GpuBuffer,
    pub index_count: u32,
    #[allow(dead_code)]
    pub local_aabb: Aabb,
}

impl GpuMesh {
    #[allow(unsafe_code)]
    pub fn upload(ctx: &VkContext, mesh: &CpuMeshData) -> Result<Self, RenderError> {
        let vb_bytes = as_byte_slice(&mesh.vertices);
        let ib_bytes = as_byte_slice(&mesh.indices);

        let host_props =
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let mut vb_stage = GpuBuffer::create(
            ctx,
            vb_bytes.len() as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_SRC,
            host_props,
        )?;
        vb_stage.write_bytes(&ctx.device, vb_bytes)?;

        let mut ib_stage = GpuBuffer::create(
            ctx,
            ib_bytes.len() as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_SRC,
            host_props,
        )?;
        ib_stage.write_bytes(&ctx.device, ib_bytes)?;

        let vertex_buffer = GpuBuffer::create(
            ctx,
            vb_bytes.len() as vk::DeviceSize,
            vk::BufferUsageFlags::VERTEX_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        let index_buffer = GpuBuffer::create(
            ctx,
            ib_bytes.len() as vk::DeviceSize,
            vk::BufferUsageFlags::INDEX_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;

        let upload_res = ctx.submit_one_shot(|device, cmd| {
            let v_copy = [vk::BufferCopy {
                src_offset: 0,
                dst_offset: 0,
                size: vb_bytes.len() as vk::DeviceSize,
            }];
            let i_copy = [vk::BufferCopy {
                src_offset: 0,
                dst_offset: 0,
                size: ib_bytes.len() as vk::DeviceSize,
            }];
            // SAFETY: Valid buffers and sizes matching staging allocations.
            unsafe {
                device.cmd_copy_buffer(cmd, vb_stage.buffer, vertex_buffer.buffer, &v_copy);
                device.cmd_copy_buffer(cmd, ib_stage.buffer, index_buffer.buffer, &i_copy);
            }
        });

        vb_stage.destroy(&ctx.device);
        ib_stage.destroy(&ctx.device);
        upload_res?;

        Ok(Self {
            vertex_buffer,
            index_buffer,
            index_count: mesh.indices.len() as u32,
            local_aabb: mesh.local_aabb,
        })
    }

    pub fn destroy(&mut self, device: &ash::Device) {
        self.vertex_buffer.destroy(device);
        self.index_buffer.destroy(device);
    }
}

pub fn to_vk_format(format: TextureFormat) -> vk::Format {
    match format {
        TextureFormat::R8Unorm => vk::Format::R8_UNORM,
        TextureFormat::R32Float => vk::Format::R32_SFLOAT,
        TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        TextureFormat::Rgba8Srgb => vk::Format::R8G8B8A8_SRGB,
        TextureFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
        TextureFormat::Rgba32Float => vk::Format::R32G32B32A32_SFLOAT,
        TextureFormat::Bc1RgbaUnorm => vk::Format::BC1_RGBA_UNORM_BLOCK,
        TextureFormat::Bc1RgbaSrgb => vk::Format::BC1_RGBA_SRGB_BLOCK,
        TextureFormat::Bc3RgbaUnorm => vk::Format::BC3_UNORM_BLOCK,
        TextureFormat::Bc3RgbaSrgb => vk::Format::BC3_SRGB_BLOCK,
        TextureFormat::Bc4RUnorm => vk::Format::BC4_UNORM_BLOCK,
        TextureFormat::Bc5RgUnorm => vk::Format::BC5_UNORM_BLOCK,
        TextureFormat::Bc7RgbaUnorm => vk::Format::BC7_UNORM_BLOCK,
        TextureFormat::Bc7RgbaSrgb => vk::Format::BC7_SRGB_BLOCK,
    }
}

pub struct GpuImage {
    pub image: vk::Image,
    pub memory: vk::DeviceMemory,
    pub view: vk::ImageView,
    #[allow(dead_code)]
    pub format: vk::Format,
    #[allow(dead_code)]
    pub width: u32,
    #[allow(dead_code)]
    pub height: u32,
    #[allow(dead_code)]
    pub mip_levels: u32,
}

impl GpuImage {
    #[allow(unsafe_code)]
    pub fn create_2d(
        ctx: &VkContext,
        width: u32,
        height: u32,
        mip_levels: u32,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        aspect: vk::ImageAspectFlags,
    ) -> Result<Self, RenderError> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width: width.max(1),
                height: height.max(1),
                depth: 1,
            })
            .mip_levels(mip_levels.max(1))
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        // SAFETY: Valid device and image create info.
        let image = unsafe { ctx.device.create_image(&info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let reqs = unsafe { ctx.device.get_image_memory_requirements(image) };
        let mem_type =
            ctx.find_memory_type(reqs.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(reqs.size)
            .memory_type_index(mem_type);
        let memory = match unsafe { ctx.device.allocate_memory(&alloc, None) } {
            Ok(m) => m,
            Err(err) => {
                unsafe { ctx.device.destroy_image(image, None) };
                return Err(RenderError::Vulkan(err.to_string()));
            }
        };
        if let Err(err) = unsafe { ctx.device.bind_image_memory(image, memory, 0) } {
            unsafe {
                ctx.device.destroy_image(image, None);
                ctx.device.free_memory(memory, None);
            }
            return Err(RenderError::Vulkan(err.to_string()));
        }

        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: aspect,
                base_mip_level: 0,
                level_count: mip_levels.max(1),
                base_array_layer: 0,
                layer_count: 1,
            });
        let view = match unsafe { ctx.device.create_image_view(&view_info, None) } {
            Ok(v) => v,
            Err(err) => {
                unsafe {
                    ctx.device.destroy_image(image, None);
                    ctx.device.free_memory(memory, None);
                }
                return Err(RenderError::Vulkan(err.to_string()));
            }
        };

        Ok(Self {
            image,
            memory,
            view,
            format,
            width,
            height,
            mip_levels: mip_levels.max(1),
        })
    }

    #[allow(unsafe_code)]
    pub fn upload_texture(ctx: &VkContext, tex: &CpuTextureData) -> Result<Self, RenderError> {
        let vk_format = to_vk_format(tex.format);
        let mip_levels = tex.mips.len().max(1) as u32;
        let gpu_img = Self::create_2d(
            ctx,
            tex.width,
            tex.height,
            mip_levels,
            vk_format,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;

        let host_props =
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let mut stage = GpuBuffer::create(
            ctx,
            tex.bytes.len() as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_SRC,
            host_props,
        )?;
        stage.write_bytes(&ctx.device, &tex.bytes)?;

        let regions: Vec<vk::BufferImageCopy> = tex
            .mips
            .iter()
            .map(|mip| vk::BufferImageCopy {
                buffer_offset: mip.offset as vk::DeviceSize,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: mip.level,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                image_extent: vk::Extent3D {
                    width: mip.width,
                    height: mip.height,
                    depth: 1,
                },
            })
            .collect();

        let upload_res = ctx.submit_one_shot(|device, cmd| {
            cmd_image_barrier2(
                device,
                cmd,
                gpu_img.image,
                vk::ImageAspectFlags::COLOR,
                0,
                mip_levels,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_WRITE,
            );
            // SAFETY: Valid staging buffer, image, layout, and mip copy regions.
            unsafe {
                device.cmd_copy_buffer_to_image(
                    cmd,
                    stage.buffer,
                    gpu_img.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &regions,
                );
            }
            cmd_image_barrier2(
                device,
                cmd,
                gpu_img.image,
                vk::ImageAspectFlags::COLOR,
                0,
                mip_levels,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::PipelineStageFlags2::FRAGMENT_SHADER,
                vk::AccessFlags2::SHADER_READ,
            );
        });

        stage.destroy(&ctx.device);
        if let Err(err) = upload_res {
            let mut tmp = gpu_img;
            tmp.destroy(&ctx.device);
            return Err(err);
        }
        Ok(gpu_img)
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, device: &ash::Device) {
        if self.view != vk::ImageView::null() {
            // SAFETY: Device is idle before destruction.
            unsafe { device.destroy_image_view(self.view, None) };
            self.view = vk::ImageView::null();
        }
        if self.image != vk::Image::null() {
            unsafe { device.destroy_image(self.image, None) };
            self.image = vk::Image::null();
        }
        if self.memory != vk::DeviceMemory::null() {
            unsafe { device.free_memory(self.memory, None) };
            self.memory = vk::DeviceMemory::null();
        }
    }
}

pub struct OffscreenTargets {
    pub width: u32,
    pub height: u32,
    pub color: GpuImage,
    pub depth: GpuImage,
    pub readback: GpuBuffer,
}

impl OffscreenTargets {
    pub fn create(ctx: &VkContext, width: u32, height: u32) -> Result<Self, RenderError> {
        let color = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::R8G8B8A8_SRGB,
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;
        let depth = GpuImage::create_2d(
            ctx,
            width,
            height,
            1,
            vk::Format::D32_SFLOAT,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
            vk::ImageAspectFlags::DEPTH,
        )?;
        let readback_bytes = (width as vk::DeviceSize) * (height as vk::DeviceSize) * 4;
        let readback = GpuBuffer::create(
            ctx,
            readback_bytes,
            vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        Ok(Self {
            width,
            height,
            color,
            depth,
            readback,
        })
    }

    pub fn destroy(&mut self, device: &ash::Device) {
        self.color.destroy(device);
        self.depth.destroy(device);
        self.readback.destroy(device);
    }
}

#[allow(unsafe_code)]
fn as_byte_slice<T: Copy>(slice: &[T]) -> &[u8] {
    // SAFETY: `T: Copy` values in `slice` are valid initialized bytes for GPU staging upload.
    unsafe { std::slice::from_raw_parts(slice.as_ptr() as *const u8, std::mem::size_of_val(slice)) }
}
