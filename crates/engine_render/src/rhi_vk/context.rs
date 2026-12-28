use crate::rhi::RenderError;
use ash::vk;
use std::ffi::{CStr, CString};
use std::os::raw::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

#[derive(Default)]
pub struct ValidationCounters {
    pub errors: AtomicU32,
    pub warnings: AtomicU32,
}

#[allow(unsafe_code)]
unsafe extern "system" fn debug_utils_callback(
    message_severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    message_type: vk::DebugUtilsMessageTypeFlagsEXT,
    p_callback_data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    p_user_data: *mut c_void,
) -> vk::Bool32 {
    if !p_user_data.is_null() {
        // SAFETY: `p_user_data` points to a heap-allocated `ValidationCounters`
        // owned by `VkContext`, kept alive until after messenger destruction.
        let counters = unsafe { &*(p_user_data as *const ValidationCounters) };
        if message_severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
            counters.errors.fetch_add(1, Ordering::Relaxed);
        } else if message_severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::WARNING) {
            counters.warnings.fetch_add(1, Ordering::Relaxed);
        }
    }

    if !p_callback_data.is_null() {
        // SAFETY: Vulkan guarantees `p_callback_data` is valid during callback invocation.
        let msg = unsafe { (*p_callback_data).message_as_c_str() }
            .map(|c| c.to_string_lossy().into_owned())
            .unwrap_or_else(|| "<empty>".to_owned());
        if message_severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
            eprintln!("[VVL ERROR {:?}] {msg}", message_type);
        } else if message_severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::WARNING) {
            eprintln!("[VVL WARN {:?}] {msg}", message_type);
        }
    }
    vk::FALSE
}

/// Core Vulkan 1.3 instance, device, queue, and validation-layer context.
///
/// Strictly isolates `unsafe` Vulkan FFI inside `engine_render::rhi_vk`.
pub struct VkContext {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub debug_utils: Option<ash::ext::debug_utils::Instance>,
    pub debug_messenger: vk::DebugUtilsMessengerEXT,
    counters_ptr: *mut ValidationCounters,
    pub validation_enabled: bool,
    pub physical_device: vk::PhysicalDevice,
    pub device_name: String,
    pub mem_properties: vk::PhysicalDeviceMemoryProperties,
    pub timestamp_period_ns: f64,
    pub timestamp_valid_bits: u32,
    pub graphics_queue_family: u32,
    pub transfer_queue_family: u32,
    pub has_dedicated_transfer_queue: bool,
    pub bindless_supported: bool,
    pub draw_indirect_count_supported: bool,
    pub multi_draw_indirect_supported: bool,
    pub ray_query_supported: bool,
    pub device: ash::Device,
    pub graphics_queue: vk::Queue,
    pub transfer_queue: vk::Queue,
    pub command_pool: vk::CommandPool,
    pub transfer_command_pool: vk::CommandPool,
    pub transfer_timeline_semaphore: vk::Semaphore,
    pub(crate) transfer_timeline_value: std::sync::atomic::AtomicU64,
    destroyed: bool,
}

// SAFETY: Vulkan handles are thread-safe to transfer when externally synchronized.
#[allow(unsafe_code)]
unsafe impl Send for VkContext {}

impl VkContext {
    #[allow(unsafe_code)]
    pub fn new(
        app_name: &str,
        enable_validation: bool,
        prefer_discrete_gpu: bool,
        surface_extensions: &[*const std::os::raw::c_char],
        enable_swapchain: bool,
    ) -> Result<Self, RenderError> {
        // SAFETY: Loads the system Vulkan loader (`libvulkan.so.1`).
        let entry = unsafe { ash::Entry::load() }
            .map_err(|err| RenderError::Vulkan(format!("failed to load Vulkan loader: {err}")))?;

        let app_c = CString::new(app_name).unwrap_or_else(|_| CString::new("engine").unwrap());
        let engine_c = CString::new("ubuntunux-engine").unwrap();
        let app_info = vk::ApplicationInfo::default()
            .application_name(&app_c)
            .application_version(vk::make_api_version(0, 0, 1, 0))
            .engine_name(&engine_c)
            .engine_version(vk::make_api_version(0, 0, 1, 0))
            .api_version(vk::API_VERSION_1_3);

        // Check whether validation layer is installed when requested.
        let validation_layer_name = c"VK_LAYER_KHRONOS_validation";
        // SAFETY: Enumerating instance layer properties with valid entry.
        let available_layers = unsafe { entry.enumerate_instance_layer_properties() }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let has_validation = enable_validation
            && available_layers.iter().any(|layer| {
                // SAFETY: Vulkan returns NUL-terminated fixed-size layer name buffer.
                (unsafe { CStr::from_ptr(layer.layer_name.as_ptr()) }) == validation_layer_name
            });

        let mut layer_names = Vec::new();
        let mut ext_names: Vec<*const std::os::raw::c_char> = surface_extensions.to_vec();
        if has_validation {
            layer_names.push(validation_layer_name.as_ptr());
            ext_names.push(ash::ext::debug_utils::NAME.as_ptr());
        }

        let counters_box = Box::new(ValidationCounters::default());
        let counters_ptr = Box::into_raw(counters_box);

        let mut debug_create_info = vk::DebugUtilsMessengerCreateInfoEXT::default()
            .message_severity(
                vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                    | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING,
            )
            .message_type(
                vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                    | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                    | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
            )
            .pfn_user_callback(Some(debug_utils_callback))
            .user_data(counters_ptr as *mut c_void);

        let mut instance_info = vk::InstanceCreateInfo::default()
            .application_info(&app_info)
            .enabled_layer_names(&layer_names)
            .enabled_extension_names(&ext_names);
        if has_validation {
            instance_info = instance_info.push_next(&mut debug_create_info);
        }

        // SAFETY: All pointers in `instance_info` outlive this call.
        let instance = match unsafe { entry.create_instance(&instance_info, None) } {
            Ok(inst) => inst,
            Err(err) => {
                // SAFETY: No messenger was created; reclaim leaked allocation.
                unsafe { drop(Box::from_raw(counters_ptr)) };
                return Err(RenderError::Vulkan(format!(
                    "vkCreateInstance failed: {err}"
                )));
            }
        };

        let (debug_utils, debug_messenger) = if has_validation {
            let loader = ash::ext::debug_utils::Instance::new(&entry, &instance);
            // SAFETY: Valid instance and debug messenger create info with live user_data.
            let messenger =
                unsafe { loader.create_debug_utils_messenger(&debug_create_info, None) }
                    .map_err(|err| RenderError::Vulkan(format!("debug messenger failed: {err}")))?;
            (Some(loader), messenger)
        } else {
            (None, vk::DebugUtilsMessengerEXT::null())
        };

        let (
            physical_device,
            graphics_queue_family,
            device_name,
            timestamp_period_ns,
            timestamp_valid_bits,
        ) = pick_physical_device(&instance, prefer_discrete_gpu, enable_swapchain)?;

        // SAFETY: Querying memory properties of a valid physical device.
        let mem_properties =
            unsafe { instance.get_physical_device_memory_properties(physical_device) };

        // Probe dedicated transfer queue family (`TRANSFER` without `GRAPHICS`).
        // SAFETY: Valid physical device queue family query.
        let qf_props =
            unsafe { instance.get_physical_device_queue_family_properties(physical_device) };
        let dedicated_transfer = qf_props.iter().enumerate().find_map(|(idx, q)| {
            (q.queue_flags.contains(vk::QueueFlags::TRANSFER)
                && !q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
            .then_some(idx as u32)
        });
        let has_dedicated_transfer_queue = dedicated_transfer.is_some();
        let transfer_queue_family = dedicated_transfer.unwrap_or(graphics_queue_family);

        let queue_priorities = [1.0_f32];
        let mut queue_infos = vec![
            vk::DeviceQueueCreateInfo::default()
                .queue_family_index(graphics_queue_family)
                .queue_priorities(&queue_priorities),
        ];
        if has_dedicated_transfer_queue {
            queue_infos.push(
                vk::DeviceQueueCreateInfo::default()
                    .queue_family_index(transfer_queue_family)
                    .queue_priorities(&queue_priorities),
            );
        }

        // Vulkan 1.1/1.2 optional descriptor indexing (Bindless), draw parameters, indirect count, timeline semaphores.
        let mut supported11 = vk::PhysicalDeviceVulkan11Features::default();
        let mut supported12 = vk::PhysicalDeviceVulkan12Features::default();
        let mut supported_features2 = vk::PhysicalDeviceFeatures2::default()
            .push_next(&mut supported11)
            .push_next(&mut supported12);
        // SAFETY: Valid physical device and properly chained feature query structs.
        unsafe {
            instance.get_physical_device_features2(physical_device, &mut supported_features2)
        };
        let bindless_supported = supported12.descriptor_binding_partially_bound == vk::TRUE
            && supported12.descriptor_binding_sampled_image_update_after_bind == vk::TRUE
            && supported12.runtime_descriptor_array == vk::TRUE
            && supported12.shader_sampled_image_array_non_uniform_indexing == vk::TRUE;
        let draw_indirect_count_supported = supported12.draw_indirect_count == vk::TRUE;
        let timeline_supported = supported12.timeline_semaphore == vk::TRUE;
        let mut features11 = vk::PhysicalDeviceVulkan11Features::default()
            .shader_draw_parameters(supported11.shader_draw_parameters == vk::TRUE);
        let mut features12 = vk::PhysicalDeviceVulkan12Features::default()
            .descriptor_binding_partially_bound(bindless_supported)
            .descriptor_binding_sampled_image_update_after_bind(bindless_supported)
            .runtime_descriptor_array(bindless_supported)
            .shader_sampled_image_array_non_uniform_indexing(bindless_supported)
            .draw_indirect_count(draw_indirect_count_supported)
            .timeline_semaphore(timeline_supported);

        // Probe optional `VK_KHR_ray_query` extension without requiring it.
        // SAFETY: Valid physical device extension enumeration.
        let ext_props = unsafe { instance.enumerate_device_extension_properties(physical_device) }
            .unwrap_or_default();
        let ray_query_supported = ext_props.iter().any(|ext| {
            // SAFETY: Vulkan returns NUL-terminated fixed-size extension name buffer.
            (unsafe { CStr::from_ptr(ext.extension_name.as_ptr()) }) == ash::khr::ray_query::NAME
        });

        // Vulkan 1.3 core features: DynamicRendering + Synchronization2 (no KHR extensions needed).
        let mut features13 = vk::PhysicalDeviceVulkan13Features::default()
            .dynamic_rendering(true)
            .synchronization2(true);
        // SAFETY: Querying supported device features for optional anisotropy.
        let supported_features = unsafe { instance.get_physical_device_features(physical_device) };
        let multi_draw_indirect_supported = supported_features.multi_draw_indirect == vk::TRUE;
        let features = vk::PhysicalDeviceFeatures::default()
            .sampler_anisotropy(supported_features.sampler_anisotropy == vk::TRUE)
            .multi_draw_indirect(multi_draw_indirect_supported);

        let mut device_exts = Vec::new();
        if enable_swapchain {
            device_exts.push(ash::khr::swapchain::NAME.as_ptr());
        }

        let device_info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queue_infos)
            .enabled_extension_names(&device_exts)
            .enabled_features(&features)
            .push_next(&mut features11)
            .push_next(&mut features12)
            .push_next(&mut features13);

        // SAFETY: Valid physical device, verified features/extensions, live pointers.
        let device = unsafe { instance.create_device(physical_device, &device_info, None) }
            .map_err(|err| RenderError::Vulkan(format!("vkCreateDevice failed: {err}")))?;
        // SAFETY: Queue index 0 was requested in `queue_infos`.
        let graphics_queue = unsafe { device.get_device_queue(graphics_queue_family, 0) };
        let transfer_queue = if has_dedicated_transfer_queue {
            // SAFETY: Dedicated transfer queue family index 0 was requested in `queue_infos`.
            unsafe { device.get_device_queue(transfer_queue_family, 0) }
        } else {
            graphics_queue
        };

        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(graphics_queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        // SAFETY: Valid logical device and queue family index.
        let command_pool = unsafe { device.create_command_pool(&pool_info, None) }
            .map_err(|err| RenderError::Vulkan(format!("vkCreateCommandPool failed: {err}")))?;

        let transfer_pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(transfer_queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        // SAFETY: Valid logical device and transfer queue family index.
        let transfer_command_pool = unsafe {
            device.create_command_pool(&transfer_pool_info, None)
        }
        .map_err(|err| RenderError::Vulkan(format!("transfer command pool failed: {err}")))?;

        let mut timeline_type = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let timeline_info = vk::SemaphoreCreateInfo::default().push_next(&mut timeline_type);
        // SAFETY: Timeline semaphore feature enabled via Vulkan 1.2 features.
        let transfer_timeline_semaphore = if timeline_supported {
            unsafe { device.create_semaphore(&timeline_info, None) }
                .map_err(|err| RenderError::Vulkan(format!("timeline semaphore failed: {err}")))?
        } else {
            vk::Semaphore::null()
        };

        Ok(Self {
            entry,
            instance,
            debug_utils,
            debug_messenger,
            counters_ptr,
            validation_enabled: has_validation,
            physical_device,
            device_name,
            mem_properties,
            timestamp_period_ns,
            timestamp_valid_bits,
            graphics_queue_family,
            transfer_queue_family,
            has_dedicated_transfer_queue,
            bindless_supported,
            draw_indirect_count_supported,
            multi_draw_indirect_supported,
            ray_query_supported,
            device,
            graphics_queue,
            transfer_queue,
            command_pool,
            transfer_command_pool,
            transfer_timeline_semaphore,
            transfer_timeline_value: AtomicU64::new(0),
            destroyed: false,
        })
    }

    #[allow(unsafe_code)]
    pub fn validation_counts(&self) -> (u32, u32) {
        if self.counters_ptr.is_null() {
            return (0, 0);
        }
        // SAFETY: `counters_ptr` stays valid until `destroy()`.
        let counters = unsafe { &*self.counters_ptr };
        (
            counters.errors.load(Ordering::Relaxed),
            counters.warnings.load(Ordering::Relaxed),
        )
    }

    pub fn find_memory_type(
        &self,
        type_filter: u32,
        properties: vk::MemoryPropertyFlags,
    ) -> Result<u32, RenderError> {
        for idx in 0..self.mem_properties.memory_type_count {
            let matches_filter = (type_filter & (1 << idx)) != 0;
            let mem_flags = self.mem_properties.memory_types[idx as usize].property_flags;
            if matches_filter && mem_flags.contains(properties) {
                return Ok(idx);
            }
        }
        Err(RenderError::Vulkan(format!(
            "no compatible memory type for filter=0x{type_filter:x}, flags={properties:?}"
        )))
    }

    #[allow(unsafe_code)]
    pub fn submit_one_shot<F>(&self, record: F) -> Result<(), RenderError>
    where
        F: FnOnce(&ash::Device, vk::CommandBuffer),
    {
        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        // SAFETY: Valid pool and device.
        let cmd = unsafe { self.device.allocate_command_buffers(&alloc_info) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?[0];
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: Valid command buffer recording sequence.
        unsafe {
            self.device
                .begin_command_buffer(cmd, &begin)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            record(&self.device, cmd);
            self.device
                .end_command_buffer(cmd)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        }

        let fence_info = vk::FenceCreateInfo::default();
        // SAFETY: Create transient fence, submit, wait, and clean up.
        let fence = unsafe { self.device.create_fence(&fence_info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let cmds = [cmd];
        let submit = vk::SubmitInfo::default().command_buffers(&cmds);
        let result = unsafe {
            self.device
                .queue_submit(self.graphics_queue, &[submit], fence)
                .and_then(|_| self.device.wait_for_fences(&[fence], true, u64::MAX))
        };
        unsafe {
            self.device.destroy_fence(fence, None);
            self.device.free_command_buffers(self.command_pool, &cmds);
        }
        result.map_err(|err| RenderError::Vulkan(err.to_string()))
    }

    #[allow(unsafe_code)]
    pub fn wait_idle(&self) {
        if !self.destroyed {
            // SAFETY: Device is still alive and valid.
            let _ = unsafe { self.device.device_wait_idle() };
        }
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self) {
        if self.destroyed {
            return;
        }
        self.destroyed = true;
        // SAFETY: Strict reverse destruction order after `device_wait_idle`.
        unsafe {
            let _ = self.device.device_wait_idle();
            if self.transfer_timeline_semaphore != vk::Semaphore::null() {
                self.device
                    .destroy_semaphore(self.transfer_timeline_semaphore, None);
                self.transfer_timeline_semaphore = vk::Semaphore::null();
            }
            if self.transfer_command_pool != vk::CommandPool::null() {
                self.device
                    .destroy_command_pool(self.transfer_command_pool, None);
                self.transfer_command_pool = vk::CommandPool::null();
            }
            if self.command_pool != vk::CommandPool::null() {
                self.device.destroy_command_pool(self.command_pool, None);
                self.command_pool = vk::CommandPool::null();
            }
            self.device.destroy_device(None);
            if let Some(loader) = self.debug_utils.take()
                && self.debug_messenger != vk::DebugUtilsMessengerEXT::null()
            {
                loader.destroy_debug_utils_messenger(self.debug_messenger, None);
                self.debug_messenger = vk::DebugUtilsMessengerEXT::null();
            }
            self.instance.destroy_instance(None);
            if !self.counters_ptr.is_null() {
                drop(Box::from_raw(self.counters_ptr));
                self.counters_ptr = std::ptr::null_mut();
            }
        }
    }
}

impl Drop for VkContext {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[allow(unsafe_code)]
fn pick_physical_device(
    instance: &ash::Instance,
    prefer_discrete_gpu: bool,
    require_swapchain: bool,
) -> Result<(vk::PhysicalDevice, u32, String, f64, u32), RenderError> {
    // SAFETY: Valid instance.
    let devices = unsafe { instance.enumerate_physical_devices() }
        .map_err(|err| RenderError::Vulkan(format!("enumerate_physical_devices failed: {err}")))?;

    let mut best: Option<(i32, vk::PhysicalDevice, u32, String, f64, u32)> = None;
    for pd in devices {
        // SAFETY: Valid physical device queries.
        let props = unsafe { instance.get_physical_device_properties(pd) };
        if props.api_version < vk::API_VERSION_1_3 {
            continue;
        }
        let mut features13 = vk::PhysicalDeviceVulkan13Features::default();
        let mut features2 = vk::PhysicalDeviceFeatures2::default().push_next(&mut features13);
        // SAFETY: Valid physical device and properly chained features struct.
        unsafe { instance.get_physical_device_features2(pd, &mut features2) };
        if features13.dynamic_rendering != vk::TRUE || features13.synchronization2 != vk::TRUE {
            continue;
        }
        if require_swapchain {
            let exts =
                unsafe { instance.enumerate_device_extension_properties(pd) }.unwrap_or_default();
            let has_sc = exts.iter().any(|e| {
                // SAFETY: NUL-terminated fixed-size extension name buffer.
                (unsafe { CStr::from_ptr(e.extension_name.as_ptr()) }) == ash::khr::swapchain::NAME
            });
            if !has_sc {
                continue;
            }
        }

        let qf_props = unsafe { instance.get_physical_device_queue_family_properties(pd) };
        let Some((qf_idx, qf)) = qf_props
            .iter()
            .enumerate()
            .find(|(_, q)| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
        else {
            continue;
        };

        let score = match props.device_type {
            vk::PhysicalDeviceType::DISCRETE_GPU => {
                if prefer_discrete_gpu {
                    300
                } else {
                    150
                }
            }
            vk::PhysicalDeviceType::INTEGRATED_GPU => 200,
            vk::PhysicalDeviceType::VIRTUAL_GPU => 100,
            vk::PhysicalDeviceType::CPU => 50,
            _ => 10,
        };
        // SAFETY: NUL-terminated fixed-size device name buffer.
        let name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let ts_period = f64::from(props.limits.timestamp_period);
        let ts_bits = qf.timestamp_valid_bits;

        if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, pd, qf_idx as u32, name, ts_period, ts_bits));
        }
    }

    best.map(|(_, pd, qf, name, ts_p, ts_b)| (pd, qf, name, ts_p, ts_b))
        .ok_or_else(|| {
            RenderError::UnsupportedDevice(
                "no Vulkan 1.3 GPU with dynamic_rendering + synchronization2 found".to_owned(),
            )
        })
}

/// Records a single Vulkan 1.3 `Synchronization2` image layout transition barrier.
#[allow(unsafe_code, clippy::too_many_arguments)]
pub fn cmd_image_barrier2(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    aspect_mask: vk::ImageAspectFlags,
    base_mip: u32,
    level_count: u32,
    old_layout: vk::ImageLayout,
    new_layout: vk::ImageLayout,
    src_stage: vk::PipelineStageFlags2,
    src_access: vk::AccessFlags2,
    dst_stage: vk::PipelineStageFlags2,
    dst_access: vk::AccessFlags2,
) {
    let barrier = vk::ImageMemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(src_access)
        .dst_stage_mask(dst_stage)
        .dst_access_mask(dst_access)
        .old_layout(old_layout)
        .new_layout(new_layout)
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask,
            base_mip_level: base_mip,
            level_count,
            base_array_layer: 0,
            layer_count: 1,
        });
    let barriers = [barrier];
    let dep = vk::DependencyInfo::default().image_memory_barriers(&barriers);
    // SAFETY: Caller ensures `cmd` is recording and `image` is valid.
    unsafe { device.cmd_pipeline_barrier2(cmd, &dep) };
}
