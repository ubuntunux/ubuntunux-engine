//! Temporal history initialization (`ssr_history`, `ssgi_history`, `froxel_history`,
//! `ocean.disp_foam`, `ocean.normal_var`), 2D/3D history copies, and `prev_scene_hdr` mip chain.

use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::full_gfx_setup::FullGraphicsTargets;
use crate::rhi_vk::full_gfx_ultra_setup::SCENE_HDR_MIPS;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

#[allow(unsafe_code)]
pub(crate) fn record_init_temporal_histories(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    t: &FullGraphicsTargets,
) {
    let range = [vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }];
    let mip_range = [vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: SCENE_HDR_MIPS,
        base_array_layer: 0,
        layer_count: 1,
    }];
    let clear_zero = vk::ClearColorValue {
        float32: [0.0, 0.0, 0.0, 0.0],
    };
    let clear_flat_ocean = vk::ClearColorValue {
        float32: [0.5, 1.0, 0.5, 0.0],
    };
    for (img, val) in [
        (t.ultra.ssr_history.image, clear_zero),
        (t.ultra.ssgi_history.image, clear_zero),
        (t.ultra.froxel_history.image, clear_zero),
        (t.ocean.disp_foam.image, clear_zero),
        (t.ocean.normal_var.image, clear_flat_ocean),
    ] {
        cmd_image_barrier2_ex(
            d,
            cmd,
            img,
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
            d.cmd_clear_color_image(
                cmd,
                img,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &val,
                &range,
            )
        };
        cmd_image_barrier2_ex(
            d,
            cmd,
            img,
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
    }
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.ultra.prev_scene_hdr.image,
        vk::ImageAspectFlags::COLOR,
        0,
        SCENE_HDR_MIPS,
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
        d.cmd_clear_color_image(
            cmd,
            t.ultra.prev_scene_hdr.image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &vk::ClearColorValue {
                float32: [0.0, 0.0, 0.0, 1.0],
            },
            &mip_range,
        )
    };
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.ultra.prev_scene_hdr.image,
        vk::ImageAspectFlags::COLOR,
        0,
        SCENE_HDR_MIPS,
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
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_copy_image_2d(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    src: vk::Image,
    src_old_layout: vk::ImageLayout,
    dst: vk::Image,
    w: u32,
    h: u32,
    depth: u32,
) {
    let xfer = vk::PipelineStageFlags2::TRANSFER;
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    cmd_image_barrier2_ex(
        d,
        cmd,
        src,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        src_old_layout,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::PipelineStageFlags2::ALL_COMMANDS,
        vk::AccessFlags2::MEMORY_WRITE,
        xfer,
        vk::AccessFlags2::TRANSFER_READ,
    );
    cmd_image_barrier2_ex(
        d,
        cmd,
        dst,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        comp,
        vk::AccessFlags2::SHADER_READ,
        xfer,
        vk::AccessFlags2::TRANSFER_WRITE,
    );
    let sub = vk::ImageSubresourceLayers {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    };
    unsafe {
        d.cmd_copy_image(
            cmd,
            src,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            dst,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[vk::ImageCopy {
                src_subresource: sub,
                src_offset: vk::Offset3D::default(),
                dst_subresource: sub,
                dst_offset: vk::Offset3D::default(),
                extent: vk::Extent3D {
                    width: w,
                    height: h,
                    depth,
                },
            }],
        );
    }
    cmd_image_barrier2_ex(
        d,
        cmd,
        src,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        xfer,
        vk::AccessFlags2::TRANSFER_READ,
        comp,
        vk::AccessFlags2::SHADER_READ,
    );
    cmd_image_barrier2_ex(
        d,
        cmd,
        dst,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        xfer,
        vk::AccessFlags2::TRANSFER_WRITE,
        comp,
        vk::AccessFlags2::SHADER_READ,
    );
}

#[allow(unsafe_code)]
pub(crate) fn record_build_scene_color_mips(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    t: &FullGraphicsTargets,
) {
    let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
    let xfer = vk::PipelineStageFlags2::TRANSFER;
    let (iw, ih) = (t.int_w, t.int_h);
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.fx.hdr_internal.image,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::GENERAL,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        comp,
        vk::AccessFlags2::SHADER_WRITE,
        xfer,
        vk::AccessFlags2::TRANSFER_READ,
    );
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.ultra.prev_scene_hdr.image,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        comp,
        vk::AccessFlags2::SHADER_READ,
        xfer,
        vk::AccessFlags2::TRANSFER_WRITE,
    );
    let sub = vk::ImageSubresourceLayers {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    };
    unsafe {
        d.cmd_copy_image(
            cmd,
            t.fx.hdr_internal.image,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            t.ultra.prev_scene_hdr.image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[vk::ImageCopy {
                src_subresource: sub,
                src_offset: vk::Offset3D::default(),
                dst_subresource: sub,
                dst_offset: vk::Offset3D::default(),
                extent: vk::Extent3D {
                    width: iw,
                    height: ih,
                    depth: 1,
                },
            }],
        );
    }
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.fx.hdr_internal.image,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::ImageLayout::GENERAL,
        xfer,
        vk::AccessFlags2::TRANSFER_READ,
        comp,
        vk::AccessFlags2::SHADER_WRITE,
    );
    cmd_image_barrier2_ex(
        d,
        cmd,
        t.ultra.prev_scene_hdr.image,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        xfer,
        vk::AccessFlags2::TRANSFER_WRITE,
        comp,
        vk::AccessFlags2::SHADER_READ,
    );

    let (mut mw, mut mh) = (iw, ih);
    for (idx, st) in t.ultra.scene_mip_stages.iter().enumerate() {
        let m = (idx + 1) as u32;
        mw = (mw / 2).max(1);
        mh = (mh / 2).max(1);
        cmd_image_barrier2_ex(
            d,
            cmd,
            t.ultra.prev_scene_hdr.image,
            vk::ImageAspectFlags::COLOR,
            m,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            comp,
            vk::AccessFlags2::NONE,
            comp,
            vk::AccessFlags2::SHADER_WRITE,
        );
        let pc = [mw, mh, 0u32, 0];
        st.dispatch(d, cmd, as_pod_bytes(&pc), mw, mh);
        cmd_image_barrier2_ex(
            d,
            cmd,
            t.ultra.prev_scene_hdr.image,
            vk::ImageAspectFlags::COLOR,
            m,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            comp,
            vk::AccessFlags2::SHADER_WRITE,
            comp,
            vk::AccessFlags2::SHADER_READ,
        );
    }
}
