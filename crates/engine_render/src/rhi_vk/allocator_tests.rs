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
