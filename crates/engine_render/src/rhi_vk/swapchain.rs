use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::profiler::VkGpuProfiler;
use crate::rhi_vk::resources::GpuImage;
use ash::vk;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

pub const MAX_FRAMES_IN_FLIGHT: usize = 2;

/// Vulkan 1.3 swapchain with per-image `render_finished` semaphores
/// to guarantee clean Validation Layer synchronization.
pub struct VkSwapchain {
    pub surface_loader: ash::khr::surface::Instance,
    pub surface: vk::SurfaceKHR,
    pub swapchain_loader: ash::khr::swapchain::Device,
    pub swapchain: vk::SwapchainKHR,
    pub format: vk::Format,
    pub extent: vk::Extent2D,
    pub images: Vec<vk::Image>,
    pub image_views: Vec<vk::ImageView>,
    pub depth: GpuImage,
    pub command_buffers: [vk::CommandBuffer; MAX_FRAMES_IN_FLIGHT],
    pub in_flight_fences: [vk::Fence; MAX_FRAMES_IN_FLIGHT],
    pub image_available_semaphores: [vk::Semaphore; MAX_FRAMES_IN_FLIGHT],
    /// Indexed by acquired swapchain image index (avoids VUID-vkQueueSubmit-pSignalSemaphores-00067).
    pub render_finished_semaphores: Vec<vk::Semaphore>,
    /// Per-frame-in-flight GPU timestamp profilers (zero cross-frame query pool race).
    pub profilers: [VkGpuProfiler; MAX_FRAMES_IN_FLIGHT],
    pub has_submitted: [bool; MAX_FRAMES_IN_FLIGHT],
    pub frame_cursor: usize,
}

impl VkSwapchain {
    #[allow(unsafe_code)]
    pub fn create(
        ctx: &VkContext,
        display_handle: RawDisplayHandle,
        window_handle: RawWindowHandle,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderError> {
        // SAFETY: Handles come from a live `winit::Window` owned by caller and outliving `VkRenderer`.
        let surface = unsafe {
            ash_window::create_surface(
                &ctx.entry,
                &ctx.instance,
                display_handle,
                window_handle,
                None,
            )
        }
        .map_err(|err| RenderError::Vulkan(format!("create_surface failed: {err}")))?;

        let surface_loader = ash::khr::surface::Instance::new(&ctx.entry, &ctx.instance);
        let supported = unsafe {
            surface_loader.get_physical_device_surface_support(
                ctx.physical_device,
                ctx.graphics_queue_family,
                surface,
            )
        }
        .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        if !supported {
            unsafe { surface_loader.destroy_surface(surface, None) };
            return Err(RenderError::UnsupportedDevice(
                "graphics queue does not support presentation on window surface".to_owned(),
            ));
        }

        let swapchain_loader = ash::khr::swapchain::Device::new(&ctx.instance, &ctx.device);
        let (swapchain, format, extent, images, image_views) = build_swapchain_resources(
            ctx,
            &surface_loader,
            surface,
            &swapchain_loader,
            width,
            height,
            vk::SwapchainKHR::null(),
        )?;

        let depth = GpuImage::create_2d(
            ctx,
            extent.width,
            extent.height,
            1,
            vk::Format::D32_SFLOAT,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
            vk::ImageAspectFlags::DEPTH,
        )?;

        let alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(ctx.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(MAX_FRAMES_IN_FLIGHT as u32);
        let cmds = unsafe { ctx.device.allocate_command_buffers(&alloc) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let command_buffers = [cmds[0], cmds[1]];

        let fence_info = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);
        let sem_info = vk::SemaphoreCreateInfo::default();
        let in_flight_fences = [
            unsafe { ctx.device.create_fence(&fence_info, None) }
                .map_err(|e| RenderError::Vulkan(e.to_string()))?,
            unsafe { ctx.device.create_fence(&fence_info, None) }
                .map_err(|e| RenderError::Vulkan(e.to_string()))?,
        ];
        let image_available_semaphores = [
            unsafe { ctx.device.create_semaphore(&sem_info, None) }
                .map_err(|e| RenderError::Vulkan(e.to_string()))?,
            unsafe { ctx.device.create_semaphore(&sem_info, None) }
                .map_err(|e| RenderError::Vulkan(e.to_string()))?,
        ];
        let mut render_finished_semaphores = Vec::with_capacity(images.len());
        for _ in 0..images.len() {
            render_finished_semaphores.push(
                unsafe { ctx.device.create_semaphore(&sem_info, None) }
                    .map_err(|e| RenderError::Vulkan(e.to_string()))?,
            );
        }

        let profilers = [
            VkGpuProfiler::new(
                &ctx.device,
                ctx.timestamp_period_ns,
                ctx.timestamp_valid_bits,
                16,
            ),
            VkGpuProfiler::new(
                &ctx.device,
                ctx.timestamp_period_ns,
                ctx.timestamp_valid_bits,
                16,
            ),
        ];

        Ok(Self {
            surface_loader,
            surface,
            swapchain_loader,
            swapchain,
            format,
            extent,
            images,
            image_views,
            depth,
            command_buffers,
            in_flight_fences,
            image_available_semaphores,
            render_finished_semaphores,
            profilers,
            has_submitted: [false; MAX_FRAMES_IN_FLIGHT],
            frame_cursor: 0,
        })
    }

    #[allow(unsafe_code)]
    pub fn recreate(
        &mut self,
        ctx: &VkContext,
        width: u32,
        height: u32,
    ) -> Result<(), RenderError> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        ctx.wait_idle();

        for view in self.image_views.drain(..) {
            // SAFETY: Device is idle.
            unsafe { ctx.device.destroy_image_view(view, None) };
        }
        for sem in self.render_finished_semaphores.drain(..) {
            unsafe { ctx.device.destroy_semaphore(sem, None) };
        }
        self.depth.destroy(&ctx.device);

        let old_sc = self.swapchain;
        let (swapchain, format, extent, images, image_views) = build_swapchain_resources(
            ctx,
            &self.surface_loader,
            self.surface,
            &self.swapchain_loader,
            width,
            height,
            old_sc,
        )?;
        unsafe { self.swapchain_loader.destroy_swapchain(old_sc, None) };

        let sem_info = vk::SemaphoreCreateInfo::default();
        let mut render_finished_semaphores = Vec::with_capacity(images.len());
        for _ in 0..images.len() {
            render_finished_semaphores.push(
                unsafe { ctx.device.create_semaphore(&sem_info, None) }
                    .map_err(|e| RenderError::Vulkan(e.to_string()))?,
            );
        }

        self.depth = GpuImage::create_2d(
            ctx,
            extent.width,
            extent.height,
            1,
            vk::Format::D32_SFLOAT,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
            vk::ImageAspectFlags::DEPTH,
        )?;
        self.swapchain = swapchain;
        self.format = format;
        self.extent = extent;
        self.images = images;
        self.image_views = image_views;
        self.render_finished_semaphores = render_finished_semaphores;
        Ok(())
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, ctx: &VkContext) {
        // SAFETY: Device is idle before teardown; destroy swapchain before surface.
        unsafe {
            for view in self.image_views.drain(..) {
                ctx.device.destroy_image_view(view, None);
            }
            self.depth.destroy(&ctx.device);
            for profiler in &mut self.profilers {
                profiler.destroy(&ctx.device);
            }
            for sem in self.render_finished_semaphores.drain(..) {
                ctx.device.destroy_semaphore(sem, None);
            }
            for sem in self.image_available_semaphores {
                if sem != vk::Semaphore::null() {
                    ctx.device.destroy_semaphore(sem, None);
                }
            }
            for fence in self.in_flight_fences {
                if fence != vk::Fence::null() {
                    ctx.device.destroy_fence(fence, None);
                }
            }
            if self.swapchain != vk::SwapchainKHR::null() {
                self.swapchain_loader
                    .destroy_swapchain(self.swapchain, None);
                self.swapchain = vk::SwapchainKHR::null();
            }
            if self.surface != vk::SurfaceKHR::null() {
                self.surface_loader.destroy_surface(self.surface, None);
                self.surface = vk::SurfaceKHR::null();
            }
        }
    }
}

type SwapchainBuildOutput = (
    vk::SwapchainKHR,
    vk::Format,
    vk::Extent2D,
    Vec<vk::Image>,
    Vec<vk::ImageView>,
);

#[allow(unsafe_code)]
fn build_swapchain_resources(
    ctx: &VkContext,
    surface_loader: &ash::khr::surface::Instance,
    surface: vk::SurfaceKHR,
    swapchain_loader: &ash::khr::swapchain::Device,
    width: u32,
    height: u32,
    old_swapchain: vk::SwapchainKHR,
) -> Result<SwapchainBuildOutput, RenderError> {
    // SAFETY: Valid physical device and surface.
    let caps = unsafe {
        surface_loader.get_physical_device_surface_capabilities(ctx.physical_device, surface)
    }
    .map_err(|err| RenderError::Vulkan(err.to_string()))?;
    let formats =
        unsafe { surface_loader.get_physical_device_surface_formats(ctx.physical_device, surface) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;

    let chosen = formats
        .iter()
        .copied()
        .find(|f| {
            matches!(
                f.format,
                vk::Format::R8G8B8A8_SRGB | vk::Format::B8G8R8A8_SRGB
            ) && f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
        })
        .unwrap_or(formats[0]);

    let extent = if caps.current_extent.width != u32::MAX {
        caps.current_extent
    } else {
        vk::Extent2D {
            width: width.clamp(caps.min_image_extent.width, caps.max_image_extent.width),
            height: height.clamp(caps.min_image_extent.height, caps.max_image_extent.height),
        }
    };

    let mut image_count = caps.min_image_count + 1;
    if caps.max_image_count > 0 && image_count > caps.max_image_count {
        image_count = caps.max_image_count;
    }

    let mut image_usage = vk::ImageUsageFlags::COLOR_ATTACHMENT;
    if caps
        .supported_usage_flags
        .contains(vk::ImageUsageFlags::TRANSFER_DST)
    {
        image_usage |= vk::ImageUsageFlags::TRANSFER_DST;
    }

    let sc_info = vk::SwapchainCreateInfoKHR::default()
        .surface(surface)
        .min_image_count(image_count)
        .image_format(chosen.format)
        .image_color_space(chosen.color_space)
        .image_extent(extent)
        .image_array_layers(1)
        .image_usage(image_usage)
        .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
        .pre_transform(caps.current_transform)
        .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
        .present_mode(vk::PresentModeKHR::FIFO)
        .clipped(true)
        .old_swapchain(old_swapchain);

    let swapchain = unsafe { swapchain_loader.create_swapchain(&sc_info, None) }
        .map_err(|err| RenderError::Vulkan(format!("create_swapchain failed: {err}")))?;
    let images = unsafe { swapchain_loader.get_swapchain_images(swapchain) }
        .map_err(|err| RenderError::Vulkan(err.to_string()))?;

    let mut image_views = Vec::with_capacity(images.len());
    for &img in &images {
        let view_info = vk::ImageViewCreateInfo::default()
            .image(img)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(chosen.format)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            });
        image_views.push(
            unsafe { ctx.device.create_image_view(&view_info, None) }
                .map_err(|err| RenderError::Vulkan(err.to_string()))?,
        );
    }

    Ok((swapchain, chosen.format, extent, images, image_views))
}
