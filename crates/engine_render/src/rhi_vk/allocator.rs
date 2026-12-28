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

/// Specification for a transient GPU image that may share memory with non-overlapping images.
#[derive(Clone, Debug)]
pub struct AliasedImageSpec {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub depth_or_layers: u32,
    pub mip_levels: u32,
    pub image_type: vk::ImageType,
    pub view_type: vk::ImageViewType,
    pub format: vk::Format,
    pub usage: vk::ImageUsageFlags,
    pub aspect: vk::ImageAspectFlags,
    pub first_pass: usize,
    pub last_pass: usize,
}

pub struct AliasedImage {
    pub name: String,
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub width: u32,
    pub height: u32,
    pub depth_or_layers: u32,
    pub mip_levels: u32,
    pub aspect: vk::ImageAspectFlags,
    pub block_index: usize,
    pub size_bytes: u64,
}

pub struct AliasedMemoryBlock {
    allocation: Option<Allocation>,
    pub size_bytes: u64,
    #[allow(dead_code)]
    pub memory_type_bits: u32,
    #[allow(dead_code)]
    pub last_pass: usize,
}

/// Pool of transient `vk::Image`s backed by shared `gpu-allocator` memory blocks via `VK_IMAGE_CREATE_ALIAS_BIT`.
#[derive(Default)]
pub struct AliasedTransientPool {
    pub images: Vec<AliasedImage>,
    blocks: Vec<AliasedMemoryBlock>,
    pub unaliased_bytes: u64,
    pub aliased_bytes: u64,
}

impl AliasedTransientPool {
    pub fn saved_bytes(&self) -> u64 {
        self.unaliased_bytes.saturating_sub(self.aliased_bytes)
    }

    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    pub fn find_image(&self, name: &str) -> Option<&AliasedImage> {
        self.images.iter().find(|img| img.name == name)
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty() && self.blocks.is_empty()
    }
}

impl L1VramPool {
    /// Creates transient images and packs non-overlapping lifetimes into shared GPU memory blocks.
    #[allow(unsafe_code)]
    pub fn allocate_aliased_images(
        &mut self,
        device: &ash::Device,
        specs: &[AliasedImageSpec],
    ) -> Result<AliasedTransientPool, RenderError> {
        if specs.is_empty() {
            return Ok(AliasedTransientPool::default());
        }
        let allocator = self
            .allocator
            .as_mut()
            .ok_or_else(|| RenderError::Vulkan("L1VramPool already shut down".to_owned()))?;

        // Sort specs by (first_pass, last_pass) while remembering original order.
        let mut ordered: Vec<(usize, &AliasedImageSpec)> = specs.iter().enumerate().collect();
        ordered.sort_by_key(|&(_, s)| (s.first_pass, s.last_pass));

        struct PendingImage<'a> {
            spec: &'a AliasedImageSpec,
            image: vk::Image,
            reqs: vk::MemoryRequirements,
            block_index: usize,
        }

        let mut pending: Vec<PendingImage<'_>> = Vec::with_capacity(specs.len());
        struct BlockPlan {
            size: u64,
            alignment: u64,
            mem_type_bits: u32,
            last_pass: usize,
        }
        let mut plans: Vec<BlockPlan> = Vec::new();
        let mut unaliased_bytes = 0u64;

        for (_, spec) in ordered {
            let mut flags = vk::ImageCreateFlags::ALIAS;
            let (depth, layers) = match spec.view_type {
                vk::ImageViewType::CUBE => {
                    flags |= vk::ImageCreateFlags::CUBE_COMPATIBLE;
                    (1, 6)
                }
                vk::ImageViewType::TYPE_2D_ARRAY => (1, spec.depth_or_layers.max(1)),
                vk::ImageViewType::TYPE_3D => (spec.depth_or_layers.max(1), 1),
                _ => (1, 1),
            };
            let info = vk::ImageCreateInfo::default()
                .flags(flags)
                .image_type(spec.image_type)
                .format(spec.format)
                .extent(vk::Extent3D {
                    width: spec.width.max(1),
                    height: spec.height.max(1),
                    depth,
                })
                .mip_levels(spec.mip_levels.max(1))
                .array_layers(layers)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(spec.usage)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED);
            // SAFETY: Valid logical device and image create info.
            let image = unsafe { device.create_image(&info, None) }
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            let reqs = unsafe { device.get_image_memory_requirements(image) };
            unaliased_bytes = unaliased_bytes.saturating_add(reqs.size);

            let block_index = if let Some((idx, bp)) =
                plans.iter_mut().enumerate().find(|(_, bp)| {
                    bp.last_pass < spec.first_pass
                        && (bp.mem_type_bits & reqs.memory_type_bits) != 0
                }) {
                bp.size = bp.size.max(reqs.size);
                bp.alignment = bp.alignment.max(reqs.alignment);
                bp.mem_type_bits &= reqs.memory_type_bits;
                bp.last_pass = spec.last_pass;
                idx
            } else {
                let idx = plans.len();
                plans.push(BlockPlan {
                    size: reqs.size,
                    alignment: reqs.alignment,
                    mem_type_bits: reqs.memory_type_bits,
                    last_pass: spec.last_pass,
                });
                idx
            };

            pending.push(PendingImage {
                spec,
                image,
                reqs,
                block_index,
            });
        }

        let mut blocks: Vec<AliasedMemoryBlock> = Vec::with_capacity(plans.len());
        let mut aliased_bytes = 0u64;
        for (idx, bp) in plans.iter().enumerate() {
            let alloc = allocator
                .allocate(&AllocationCreateDesc {
                    name: &format!("rg_transient_block_{idx}"),
                    requirements: vk::MemoryRequirements {
                        size: bp.size,
                        alignment: bp.alignment,
                        memory_type_bits: bp.mem_type_bits,
                    },
                    location: MemoryLocation::GpuOnly,
                    linear: false,
                    allocation_scheme: AllocationScheme::GpuAllocatorManaged,
                })
                .map_err(|err| {
                    for p in &pending {
                        unsafe { device.destroy_image(p.image, None) };
                    }
                    RenderError::Vulkan(format!("aliased block alloc failed: {err}"))
                })?;
            self.active_allocations += 1;
            self.total_allocated_bytes += bp.size;
            aliased_bytes = aliased_bytes.saturating_add(bp.size);
            blocks.push(AliasedMemoryBlock {
                allocation: Some(alloc),
                size_bytes: bp.size,
                memory_type_bits: bp.mem_type_bits,
                last_pass: bp.last_pass,
            });
        }

        let mut images = Vec::with_capacity(pending.len());
        for p in pending {
            let blk_alloc = blocks[p.block_index]
                .allocation
                .as_ref()
                .expect("block allocation live");
            // SAFETY: Image was created with ALIAS flag and block meets max size/alignment/type.
            unsafe { device.bind_image_memory(p.image, blk_alloc.memory(), blk_alloc.offset()) }
                .map_err(|err| RenderError::Vulkan(format!("bind aliased image failed: {err}")))?;
            let layer_count = match p.spec.view_type {
                vk::ImageViewType::CUBE => 6,
                vk::ImageViewType::TYPE_2D_ARRAY => p.spec.depth_or_layers.max(1),
                _ => 1,
            };
            let view_info = vk::ImageViewCreateInfo::default()
                .image(p.image)
                .view_type(p.spec.view_type)
                .format(p.spec.format)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: p.spec.aspect,
                    base_mip_level: 0,
                    level_count: p.spec.mip_levels.max(1),
                    base_array_layer: 0,
                    layer_count,
                });
            let view = unsafe { device.create_image_view(&view_info, None) }
                .map_err(|err| RenderError::Vulkan(err.to_string()))?;
            images.push(AliasedImage {
                name: p.spec.name.clone(),
                image: p.image,
                view,
                format: p.spec.format,
                width: p.spec.width.max(1),
                height: p.spec.height.max(1),
                depth_or_layers: p.spec.depth_or_layers.max(1),
                mip_levels: p.spec.mip_levels.max(1),
                aspect: p.spec.aspect,
                block_index: p.block_index,
                size_bytes: p.reqs.size,
            });
        }

        Ok(AliasedTransientPool {
            images,
            blocks,
            unaliased_bytes,
            aliased_bytes,
        })
    }

    /// Destroys all aliased images/views first and then frees each shared block once.
    #[allow(unsafe_code)]
    pub fn free_aliased_pool(&mut self, device: &ash::Device, pool: &mut AliasedTransientPool) {
        for mut img in pool.images.drain(..) {
            if img.view != vk::ImageView::null() {
                // SAFETY: Caller ensures GPU work referencing pool has completed.
                unsafe { device.destroy_image_view(img.view, None) };
                img.view = vk::ImageView::null();
            }
            if img.image != vk::Image::null() {
                unsafe { device.destroy_image(img.image, None) };
                img.image = vk::Image::null();
            }
        }
        if let Some(allocator) = self.allocator.as_mut() {
            for mut blk in pool.blocks.drain(..) {
                if let Some(alloc) = blk.allocation.take() {
                    let _ = allocator.free(alloc);
                    self.active_allocations = self.active_allocations.saturating_sub(1);
                    self.total_allocated_bytes =
                        self.total_allocated_bytes.saturating_sub(blk.size_bytes);
                }
            }
        } else {
            pool.blocks.clear();
        }
        pool.unaliased_bytes = 0;
        pool.aliased_bytes = 0;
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

    #[test]
    fn l1_vram_pool_aliases_non_overlapping_transient_images() {
        let Ok(ctx) = VkContext::new("l1_alias_test", true, true, &[], false) else {
            return;
        };
        let mut pool = L1VramPool::new(&ctx, DEFAULT_UPLOAD_BUDGET_BYTES).unwrap();
        let specs = [
            AliasedImageSpec {
                name: "rt_early".to_owned(),
                width: 512,
                height: 512,
                depth_or_layers: 1,
                mip_levels: 1,
                image_type: vk::ImageType::TYPE_2D,
                view_type: vk::ImageViewType::TYPE_2D,
                format: vk::Format::R8G8B8A8_UNORM,
                usage: vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
                aspect: vk::ImageAspectFlags::COLOR,
                first_pass: 0,
                last_pass: 0,
            },
            AliasedImageSpec {
                name: "rt_late".to_owned(),
                width: 512,
                height: 512,
                depth_or_layers: 1,
                mip_levels: 1,
                image_type: vk::ImageType::TYPE_2D,
                view_type: vk::ImageViewType::TYPE_2D,
                format: vk::Format::R8G8B8A8_UNORM,
                usage: vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_DST,
                aspect: vk::ImageAspectFlags::COLOR,
                first_pass: 2,
                last_pass: 3,
            },
        ];
        let mut aliased = pool.allocate_aliased_images(&ctx.device, &specs).unwrap();
        assert_eq!(aliased.images.len(), 2);
        assert_eq!(aliased.block_count(), 1);
        assert!(
            aliased.saved_bytes() > 0,
            "expected real VRAM aliasing savings"
        );
        pool.free_aliased_pool(&ctx.device, &mut aliased);
        assert_eq!(pool.active_allocations, 0);

        let (errs, warns) = ctx.validation_counts();
        pool.shutdown(&ctx.device);
        let mut ctx = ctx;
        ctx.destroy();
        assert_eq!(errs, 0);
        assert_eq!(warns, 0);
    }
}
