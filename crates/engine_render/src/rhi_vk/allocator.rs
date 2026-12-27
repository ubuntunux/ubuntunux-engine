//! `L1` VRAM sub-allocation pool powered by `gpu-allocator` (`Phase 3`, `ADR-010`).
//!
//! Tracks per-frame upload budget (`16 MiB/frame` default) and `N`-frame deferred
//! GPU resource retirement to avoid runtime `vkAllocateMemory` stalls and leaks.

use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use ash::vk;
use gpu_allocator::MemoryLocation;
use gpu_allocator::vulkan::{
    Allocation, AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc,
};
use std::collections::VecDeque;

pub const DEFAULT_UPLOAD_BUDGET_BYTES: u64 = 16 * 1024 * 1024;

pub struct PooledBuffer {
    pub buffer: vk::Buffer,
    allocation: Option<Allocation>,
    pub size: u64,
}

/// Tracks per-frame staging/upload byte budget preventing streaming spikes.
#[derive(Clone, Copy, Debug)]
pub struct UploadBudgetTracker {
    pub budget_bytes_per_frame: u64,
    pub used_bytes_this_frame: u64,
}

impl UploadBudgetTracker {
    pub fn new(budget_bytes_per_frame: u64) -> Self {
        Self {
            budget_bytes_per_frame,
            used_bytes_this_frame: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.used_bytes_this_frame = 0;
    }

    pub fn try_consume(&mut self, bytes: u64) -> bool {
        if self.used_bytes_this_frame.saturating_add(bytes) <= self.budget_bytes_per_frame {
            self.used_bytes_this_frame += bytes;
            true
        } else {
            false
        }
    }

    pub fn remaining(&self) -> u64 {
        self.budget_bytes_per_frame
            .saturating_sub(self.used_bytes_this_frame)
    }
}

/// `N`-frame fence-deferred retirement queue preventing in-flight use-after-free.
#[derive(Default)]
pub struct DeferredRetireQueue {
    entries: VecDeque<(u64, PooledBuffer)>,
}

impl DeferredRetireQueue {
    pub fn push(&mut self, retire_frame: u64, buf: PooledBuffer) {
        self.entries.push_back((retire_frame, buf));
    }

    pub fn drain_ready(&mut self, completed_frame: u64) -> Vec<PooledBuffer> {
        let mut ready = Vec::new();
        let mut remaining = VecDeque::new();
        while let Some((frame, buf)) = self.entries.pop_front() {
            if frame <= completed_frame {
                ready.push(buf);
            } else {
                remaining.push_back((frame, buf));
            }
        }
        self.entries = remaining;
        ready
    }

    pub fn drain_all(&mut self) -> Vec<PooledBuffer> {
        self.entries.drain(..).map(|(_, b)| b).collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// `L1` VRAM sub-allocator wrapping `gpu_allocator::vulkan::Allocator`.
pub struct L1VramPool {
    allocator: Option<Allocator>,
    pub upload_budget: UploadBudgetTracker,
    pub retire_queue: DeferredRetireQueue,
    pub active_allocations: u64,
    pub total_allocated_bytes: u64,
}

impl L1VramPool {
    #[allow(unsafe_code)]
    pub fn new(ctx: &VkContext, upload_budget_bytes: u64) -> Result<Self, RenderError> {
        let desc = AllocatorCreateDesc {
            instance: ctx.instance.clone(),
            device: ctx.device.clone(),
            physical_device: ctx.physical_device,
            debug_settings: Default::default(),
            buffer_device_address: false,
            allocation_sizes: Default::default(),
        };
        let allocator = Allocator::new(&desc)
            .map_err(|err| RenderError::Vulkan(format!("gpu-allocator init failed: {err}")))?;
        Ok(Self {
            allocator: Some(allocator),
            upload_budget: UploadBudgetTracker::new(upload_budget_bytes),
            retire_queue: DeferredRetireQueue::default(),
            active_allocations: 0,
            total_allocated_bytes: 0,
        })
    }

    #[allow(unsafe_code)]
    pub fn allocate_buffer(
        &mut self,
        device: &ash::Device,
        name: &str,
        size: u64,
        usage: vk::BufferUsageFlags,
        location: MemoryLocation,
    ) -> Result<PooledBuffer, RenderError> {
        let alloc_size = size.max(16);
        let info = vk::BufferCreateInfo::default()
            .size(alloc_size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: Valid logical device and buffer create info.
        let buffer = unsafe { device.create_buffer(&info, None) }
            .map_err(|err| RenderError::Vulkan(err.to_string()))?;
        let reqs = unsafe { device.get_buffer_memory_requirements(buffer) };

        let allocator = self
            .allocator
            .as_mut()
            .ok_or_else(|| RenderError::Vulkan("L1VramPool already shut down".to_owned()))?;
        let allocation = match allocator.allocate(&AllocationCreateDesc {
            name,
            requirements: reqs,
            location,
            linear: true,
            allocation_scheme: AllocationScheme::GpuAllocatorManaged,
        }) {
            Ok(a) => a,
            Err(err) => {
                unsafe { device.destroy_buffer(buffer, None) };
                return Err(RenderError::Vulkan(format!("VRAM sub-alloc failed: {err}")));
            }
        };

        // SAFETY: Binding buffer to freshly allocated sub-range from `gpu-allocator`.
        if let Err(err) =
            unsafe { device.bind_buffer_memory(buffer, allocation.memory(), allocation.offset()) }
        {
            let _ = allocator.free(allocation);
            unsafe { device.destroy_buffer(buffer, None) };
            return Err(RenderError::Vulkan(err.to_string()));
        }

        self.active_allocations += 1;
        self.total_allocated_bytes += reqs.size;
        Ok(PooledBuffer {
            buffer,
            allocation: Some(allocation),
            size: reqs.size,
        })
    }

    #[allow(unsafe_code)]
    pub fn free_buffer(&mut self, device: &ash::Device, mut buf: PooledBuffer) {
        if let Some(alloc) = buf.allocation.take()
            && let Some(allocator) = self.allocator.as_mut()
        {
            let _ = allocator.free(alloc);
            self.active_allocations = self.active_allocations.saturating_sub(1);
            self.total_allocated_bytes = self.total_allocated_bytes.saturating_sub(buf.size);
        }
        if buf.buffer != vk::Buffer::null() {
            // SAFETY: Caller ensures GPU is no longer referencing `buf.buffer`.
            unsafe { device.destroy_buffer(buf.buffer, None) };
            buf.buffer = vk::Buffer::null();
        }
    }

    pub fn retire_buffer(&mut self, buf: PooledBuffer, current_frame: u64, delay_frames: u64) {
        self.retire_queue
            .push(current_frame.saturating_add(delay_frames), buf);
    }

    pub fn flush_ready(&mut self, device: &ash::Device, completed_frame: u64) -> usize {
        let ready = self.retire_queue.drain_ready(completed_frame);
        let count = ready.len();
        for buf in ready {
            self.free_buffer(device, buf);
        }
        count
    }

    pub fn shutdown(&mut self, device: &ash::Device) {
        let all = self.retire_queue.drain_all();
        for buf in all {
            self.free_buffer(device, buf);
        }
        drop(self.allocator.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l1_vram_pool_suballocates_tracks_budget_and_retires_cleanly() {
        let Ok(ctx) = VkContext::new("l1_pool_test", true, true, &[], false) else {
            return; // Gracefully skip on hosts without a Vulkan driver.
        };
        let mut pool = L1VramPool::new(&ctx, DEFAULT_UPLOAD_BUDGET_BYTES)
            .expect("gpu-allocator initializes on Vulkan 1.3");
        assert!(pool.upload_budget.try_consume(4 * 1024 * 1024));
        assert!(!pool.upload_budget.try_consume(14 * 1024 * 1024));
        assert_eq!(pool.upload_budget.remaining(), 12 * 1024 * 1024);

        let b1 = pool
            .allocate_buffer(
                &ctx.device,
                "mesh_vb_test",
                65_536,
                vk::BufferUsageFlags::VERTEX_BUFFER,
                MemoryLocation::GpuOnly,
            )
            .unwrap();
        let b2 = pool
            .allocate_buffer(
                &ctx.device,
                "indirect_args_test",
                4_096,
                vk::BufferUsageFlags::INDIRECT_BUFFER,
                MemoryLocation::CpuToGpu,
            )
            .unwrap();
        assert_eq!(pool.active_allocations, 2);
        pool.retire_buffer(b1, 1, 2);
        pool.retire_buffer(b2, 1, 3);
        assert_eq!(pool.flush_ready(&ctx.device, 2), 0);
        assert_eq!(pool.flush_ready(&ctx.device, 3), 1);
        assert_eq!(pool.flush_ready(&ctx.device, 4), 1);
        assert_eq!(pool.active_allocations, 0);

        let (errs, warns) = ctx.validation_counts();
        pool.shutdown(&ctx.device);
        let mut ctx = ctx;
        ctx.destroy();
        assert_eq!(errs, 0, "unexpected VVL errors");
        assert_eq!(warns, 0, "unexpected VVL warnings");
    }
}
