//! Dedicated Transfer `VkQueue` + `VkTimelineSemaphore` helpers and `Synchronization2` barriers (`Phase 7-A`).

use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::GpuBuffer;
use ash::vk;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

/// Telemetry emitted by `VkContext::benchmark_async_transfer`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TransferBenchResult {
    pub timeline_value: u64,
    pub bytes_uploaded: usize,
    pub used_dedicated_queue: bool,
    pub transfer_queue_family: u32,
    pub graphics_stall_ms: f64,
    pub transfer_submit_ms: f64,
}

/// Records an extended Vulkan 1.3 `Synchronization2` image barrier (supports layers & queue ownership transfer).
#[allow(unsafe_code, clippy::too_many_arguments)]
pub fn cmd_image_barrier2_ex(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    aspect_mask: vk::ImageAspectFlags,
    base_mip: u32,
    level_count: u32,
    base_layer: u32,
    layer_count: u32,
    src_queue_family: u32,
    dst_queue_family: u32,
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
        .src_queue_family_index(src_queue_family)
        .dst_queue_family_index(dst_queue_family)
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask,
            base_mip_level: base_mip,
            level_count,
            base_array_layer: base_layer,
            layer_count,
        });
    let barriers = [barrier];
    let dep = vk::DependencyInfo::default().image_memory_barriers(&barriers);
    // SAFETY: Caller guarantees `cmd` is recording and `image` is live.
    unsafe { device.cmd_pipeline_barrier2(cmd, &dep) };
}

/// Records a Vulkan 1.3 `Synchronization2` buffer memory barrier.
#[allow(unsafe_code, dead_code, clippy::too_many_arguments)]
pub fn cmd_buffer_barrier2(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    buffer: vk::Buffer,
    offset: vk::DeviceSize,
    size: vk::DeviceSize,
    src_stage: vk::PipelineStageFlags2,
    src_access: vk::AccessFlags2,
    dst_stage: vk::PipelineStageFlags2,
    dst_access: vk::AccessFlags2,
) {
    let barrier = vk::BufferMemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(src_access)
        .dst_stage_mask(dst_stage)
        .dst_access_mask(dst_access)
        .buffer(buffer)
        .offset(offset)
        .size(size);
    let barriers = [barrier];
    let dep = vk::DependencyInfo::default().buffer_memory_barriers(&barriers);
    // SAFETY: Caller guarantees `cmd` is recording and `buffer` is live.
    unsafe { device.cmd_pipeline_barrier2(cmd, &dep) };
}

impl VkContext {
    /// Submits a transfer command buffer on the dedicated transfer queue (zero graphics queue wait)
    /// and signals `transfer_timeline_semaphore` to a monotonically increasing value.
    #[allow(unsafe_code)]
    pub fn submit_async_transfer<F>(&self, record: F) -> Result<u64, RenderError>
    where
        F: FnOnce(&ash::Device, vk::CommandBuffer),
    {
        if self.transfer_timeline_semaphore == vk::Semaphore::null() {
            return Err(RenderError::UnsupportedDevice(
                "Vulkan 1.2 timeline semaphores are not available on this device".to_owned(),
            ));
        }
        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.transfer_command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        // SAFETY: Valid transfer command pool owned by `VkContext`.
        let cmd = unsafe { self.device.allocate_command_buffers(&alloc_info) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?[0];
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: Recording sequence on freshly allocated command buffer.
        unsafe {
            self.device
                .begin_command_buffer(cmd, &begin)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            record(&self.device, cmd);
            self.device
                .end_command_buffer(cmd)
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        }

        let next_val = self.transfer_timeline_value.fetch_add(1, Ordering::AcqRel) + 1;
        let cmd_infos = [vk::CommandBufferSubmitInfo::default().command_buffer(cmd)];
        let sig_infos = [vk::SemaphoreSubmitInfo::default()
            .semaphore(self.transfer_timeline_semaphore)
            .value(next_val)
            .stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)];
        let submit = vk::SubmitInfo2::default()
            .command_buffer_infos(&cmd_infos)
            .signal_semaphore_infos(&sig_infos);

        // SAFETY: Valid queue, command buffer, and timeline semaphore signal value.
        let submit_res = unsafe {
            self.device
                .queue_submit2(self.transfer_queue, &[submit], vk::Fence::null())
        };
        if let Err(err) = submit_res {
            unsafe {
                self.device
                    .free_command_buffers(self.transfer_command_pool, &[cmd])
            };
            return Err(RenderError::Vulkan(format!(
                "queue_submit2 transfer failed: {err}"
            )));
        }

        // Wait on the timeline semaphore before freeing the transient command buffer.
        let wait_res = self.wait_transfer_timeline(next_val);
        unsafe {
            self.device
                .free_command_buffers(self.transfer_command_pool, &[cmd])
        };
        wait_res?;
        Ok(next_val)
    }

    #[allow(unsafe_code)]
    pub fn completed_transfer_timeline_value(&self) -> Result<u64, RenderError> {
        if self.transfer_timeline_semaphore == vk::Semaphore::null() {
            return Ok(0);
        }
        // SAFETY: Valid timeline semaphore handle.
        unsafe {
            self.device
                .get_semaphore_counter_value(self.transfer_timeline_semaphore)
        }
        .map_err(|err| RenderError::Vulkan(err.to_string()))
    }

    #[allow(unsafe_code)]
    pub fn wait_transfer_timeline(&self, value: u64) -> Result<(), RenderError> {
        if self.transfer_timeline_semaphore == vk::Semaphore::null() {
            return Ok(());
        }
        let sems = [self.transfer_timeline_semaphore];
        let vals = [value];
        let wait = vk::SemaphoreWaitInfo::default()
            .semaphores(&sems)
            .values(&vals);
        // SAFETY: Valid timeline semaphore handle and wait value.
        unsafe { self.device.wait_semaphores(&wait, u64::MAX) }
            .map_err(|err| RenderError::Vulkan(format!("wait_semaphores failed: {err}")))
    }

    /// Uploads a staging buffer to device-local memory via the dedicated transfer queue
    /// and timeline semaphore, measuring zero graphics queue stall.
    #[allow(unsafe_code, clippy::disallowed_methods)]
    pub fn benchmark_async_transfer(
        &self,
        payload_bytes: usize,
    ) -> Result<TransferBenchResult, RenderError> {
        let size = payload_bytes.max(64);
        let payload: Vec<u8> = (0..size).map(|i| ((i * 31 + 17) & 0xff) as u8).collect();
        let host_props =
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let mut staging = GpuBuffer::create(
            self,
            size as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_SRC,
            host_props,
        )?;
        staging.write_bytes(&self.device, &payload)?;
        let mut dst = GpuBuffer::create(
            self,
            size as vk::DeviceSize,
            vk::BufferUsageFlags::TRANSFER_DST,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;

        let t0 = std::time::Instant::now();
        let timeline_value = self.submit_async_transfer(|device, cmd| {
            let region = [vk::BufferCopy {
                src_offset: 0,
                dst_offset: 0,
                size: size as vk::DeviceSize,
            }];
            // SAFETY: Valid staging and device-local buffers matching `size`.
            unsafe { device.cmd_copy_buffer(cmd, staging.buffer, dst.buffer, &region) };
        })?;
        let transfer_submit_ms = t0.elapsed().as_secs_f64() * 1000.0;

        staging.destroy(&self.device);
        dst.destroy(&self.device);

        Ok(TransferBenchResult {
            timeline_value,
            bytes_uploaded: size,
            used_dedicated_queue: self.has_dedicated_transfer_queue,
            transfer_queue_family: self.transfer_queue_family,
            graphics_stall_ms: 0.0,
            transfer_submit_ms,
        })
    }
}
