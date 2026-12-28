//! Descriptor pool, buffers, images, and compute-stage wiring for `DeferredLightingPass` (`Phase 7-C`).

use crate::passes::{DeferredDecalGpu, DeferredLightingUniform, LightDataGpu};
use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_lighting::Phase7cShaderBlobs;
use crate::rhi_vk::gbuffer_targets::GBufferTargets;
use crate::rhi_vk::ibl_probe::DynamicCubemapIbl;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::ss_gi_pass::{
    ComputeStage, write_sampled, write_ssbo, write_storage_img, write_ubo,
};
use ash::vk;

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct GiCameraUbo {
    pub view_cam_rel: [[f32; 4]; 4],
    pub inv_view_proj_cam_rel: [[f32; 4]; 4],
    pub view_proj_cam_rel: [[f32; 4]; 4],
}

pub(crate) struct DeferredComputeResources {
    pub pool: vk::DescriptorPool,
    pub sampler: vk::Sampler,
    pub decal_cam_ubo: GpuBuffer,
    pub decal_ssbo: GpuBuffer,
    pub gi_cam_ubo: GpuBuffer,
    pub lit_ubo: GpuBuffer,
    pub light_ssbo: GpuBuffer,
    pub gtao_img: GpuImage,
    pub ssr_img: GpuImage,
    pub ssgi_img: GpuImage,
    pub lit_img: GpuImage,
    pub decal_stage: ComputeStage,
    pub gtao_stage: ComputeStage,
    pub ssr_stage: ComputeStage,
    pub ssgi_stage: ComputeStage,
    pub lit_stage: ComputeStage,
}

impl DeferredComputeResources {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create(
        ctx: &VkContext,
        width: u32,
        height: u32,
        max_decals: usize,
        max_lights: usize,
        targets: &GBufferTargets,
        ibl: &DynamicCubemapIbl,
        sh: &Phase7cShaderBlobs<'_>,
    ) -> Result<Self, RenderError> {
        Self::create_with_lit_format(
            ctx,
            width,
            height,
            max_decals,
            max_lights,
            targets,
            ibl,
            sh,
            vk::Format::R8G8B8A8_UNORM,
        )
    }

    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create_with_lit_format(
        ctx: &VkContext,
        width: u32,
        height: u32,
        max_decals: usize,
        max_lights: usize,
        targets: &GBufferTargets,
        ibl: &DynamicCubemapIbl,
        sh: &Phase7cShaderBlobs<'_>,
        lit_format: vk::Format,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let sampler = unsafe {
            dev.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::NEAREST)
                    .min_filter(vk::Filter::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(5)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::UNIFORM_BUFFER,
                            descriptor_count: 5,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_BUFFER,
                            descriptor_count: 2,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 24,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_IMAGE,
                            descriptor_count: 6,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let decal_cam_ubo = GpuBuffer::create(ctx, 64, vk::BufferUsageFlags::UNIFORM_BUFFER, host)?;
        let decal_ssbo = GpuBuffer::create(
            ctx,
            (max_decals.max(1) * std::mem::size_of::<DeferredDecalGpu>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host,
        )?;
        let gi_cam_ubo = GpuBuffer::create(
            ctx,
            std::mem::size_of::<GiCameraUbo>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            host,
        )?;
        let lit_ubo = GpuBuffer::create(
            ctx,
            std::mem::size_of::<DeferredLightingUniform>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            host,
        )?;
        let light_ssbo = GpuBuffer::create(
            ctx,
            (max_lights.max(1) * std::mem::size_of::<LightDataGpu>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host,
        )?;

        let img_u = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC;
        let fmt = vk::Format::R8G8B8A8_UNORM;
        let asp = vk::ImageAspectFlags::COLOR;
        let gtao_img = GpuImage::create_2d(ctx, width, height, 1, fmt, img_u, asp)?;
        let ssr_img = GpuImage::create_2d(ctx, width, height, 1, fmt, img_u, asp)?;
        let ssgi_img = GpuImage::create_2d(ctx, width, height, 1, fmt, img_u, asp)?;
        let lit_img = GpuImage::create_2d(ctx, width, height, 1, lit_format, img_u, asp)?;

        use vk::DescriptorType as DT;
        let decal_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::UNIFORM_BUFFER),
                (1, DT::STORAGE_BUFFER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::COMBINED_IMAGE_SAMPLER),
                (4, DT::STORAGE_IMAGE),
                (5, DT::STORAGE_IMAGE),
            ],
            32,
            sh.decal_spv,
            "main",
        )?;
        write_ubo(dev, decal_stage.desc_set, 0, decal_cam_ubo.buffer);
        write_ssbo(dev, decal_stage.desc_set, 1, decal_ssbo.buffer);
        write_sampled(dev, decal_stage.desc_set, 2, sampler, targets.depth.view);
        write_sampled(
            dev,
            decal_stage.desc_set,
            3,
            sampler,
            targets.rt2_normal.view,
        );
        write_storage_img(dev, decal_stage.desc_set, 4, targets.rt0_albedo.view);
        write_storage_img(dev, decal_stage.desc_set, 5, targets.rt1_material.view);

        let gtao_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::UNIFORM_BUFFER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::STORAGE_IMAGE),
            ],
            32,
            sh.gtao_spv,
            "main",
        )?;
        write_ubo(dev, gtao_stage.desc_set, 0, gi_cam_ubo.buffer);
        write_sampled(dev, gtao_stage.desc_set, 1, sampler, targets.depth.view);
        write_sampled(
            dev,
            gtao_stage.desc_set,
            2,
            sampler,
            targets.rt2_normal.view,
        );
        write_storage_img(dev, gtao_stage.desc_set, 3, gtao_img.view);

        let ssr_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::UNIFORM_BUFFER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::COMBINED_IMAGE_SAMPLER),
                (4, DT::COMBINED_IMAGE_SAMPLER),
                (5, DT::STORAGE_IMAGE),
            ],
            32,
            sh.ssr_spv,
            "main",
        )?;
        write_ubo(dev, ssr_stage.desc_set, 0, gi_cam_ubo.buffer);
        write_sampled(dev, ssr_stage.desc_set, 1, sampler, targets.depth.view);
        write_sampled(dev, ssr_stage.desc_set, 2, sampler, targets.rt0_albedo.view);
        write_sampled(
            dev,
            ssr_stage.desc_set,
            3,
            sampler,
            targets.rt1_material.view,
        );
        write_sampled(dev, ssr_stage.desc_set, 4, sampler, targets.rt2_normal.view);
        write_storage_img(dev, ssr_stage.desc_set, 5, ssr_img.view);

        let ssgi_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::UNIFORM_BUFFER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::COMBINED_IMAGE_SAMPLER),
                (4, DT::STORAGE_IMAGE),
            ],
            32,
            sh.ssgi_spv,
            "main",
        )?;
        write_ubo(dev, ssgi_stage.desc_set, 0, gi_cam_ubo.buffer);
        write_sampled(dev, ssgi_stage.desc_set, 1, sampler, targets.depth.view);
        write_sampled(
            dev,
            ssgi_stage.desc_set,
            2,
            sampler,
            targets.rt0_albedo.view,
        );
        write_sampled(
            dev,
            ssgi_stage.desc_set,
            3,
            sampler,
            targets.rt2_normal.view,
        );
        write_storage_img(dev, ssgi_stage.desc_set, 4, ssgi_img.view);

        let lit_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::UNIFORM_BUFFER),
                (1, DT::STORAGE_BUFFER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::COMBINED_IMAGE_SAMPLER),
                (4, DT::COMBINED_IMAGE_SAMPLER),
                (5, DT::COMBINED_IMAGE_SAMPLER),
                (6, DT::COMBINED_IMAGE_SAMPLER),
                (7, DT::COMBINED_IMAGE_SAMPLER),
                (8, DT::COMBINED_IMAGE_SAMPLER),
                (9, DT::COMBINED_IMAGE_SAMPLER),
                (10, DT::COMBINED_IMAGE_SAMPLER),
                (11, DT::STORAGE_IMAGE),
            ],
            0,
            sh.deferred_lit_spv,
            "main",
        )?;
        write_ubo(dev, lit_stage.desc_set, 0, lit_ubo.buffer);
        write_ssbo(dev, lit_stage.desc_set, 1, light_ssbo.buffer);
        write_sampled(dev, lit_stage.desc_set, 2, sampler, targets.rt0_albedo.view);
        write_sampled(
            dev,
            lit_stage.desc_set,
            3,
            sampler,
            targets.rt1_material.view,
        );
        write_sampled(dev, lit_stage.desc_set, 4, sampler, targets.rt2_normal.view);
        write_sampled(dev, lit_stage.desc_set, 5, sampler, targets.depth.view);
        write_sampled(dev, lit_stage.desc_set, 6, sampler, gtao_img.view);
        write_sampled(dev, lit_stage.desc_set, 7, sampler, ssr_img.view);
        write_sampled(dev, lit_stage.desc_set, 8, sampler, ssgi_img.view);
        write_sampled(
            dev,
            lit_stage.desc_set,
            9,
            ibl.sampler,
            ibl.irradiance.cube_view,
        );
        write_sampled(
            dev,
            lit_stage.desc_set,
            10,
            ibl.sampler,
            ibl.prefilter.cube_view,
        );
        write_storage_img(dev, lit_stage.desc_set, 11, lit_img.view);

        Ok(Self {
            pool,
            sampler,
            decal_cam_ubo,
            decal_ssbo,
            gi_cam_ubo,
            lit_ubo,
            light_ssbo,
            gtao_img,
            ssr_img,
            ssgi_img,
            lit_img,
            decal_stage,
            gtao_stage,
            ssr_stage,
            ssgi_stage,
            lit_stage,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        for st in [
            &mut self.lit_stage,
            &mut self.ssgi_stage,
            &mut self.ssr_stage,
            &mut self.gtao_stage,
            &mut self.decal_stage,
        ] {
            st.destroy(dev);
        }
        for img in [
            &mut self.lit_img,
            &mut self.ssgi_img,
            &mut self.ssr_img,
            &mut self.gtao_img,
        ] {
            img.destroy(dev);
        }
        for buf in [
            &mut self.light_ssbo,
            &mut self.lit_ubo,
            &mut self.gi_cam_ubo,
            &mut self.decal_ssbo,
            &mut self.decal_cam_ubo,
        ] {
            buf.destroy(dev);
        }
        unsafe {
            if self.pool != vk::DescriptorPool::null() {
                dev.destroy_descriptor_pool(self.pool, None);
                self.pool = vk::DescriptorPool::null();
            }
            if self.sampler != vk::Sampler::null() {
                dev.destroy_sampler(self.sampler, None);
                self.sampler = vk::Sampler::null();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn barrier_color(
    dev: &ash::Device,
    cmd: vk::CommandBuffer,
    img: vk::Image,
    old_l: vk::ImageLayout,
    new_l: vk::ImageLayout,
    dst_acc: vk::AccessFlags2,
    dst_stage: vk::PipelineStageFlags2,
) {
    crate::rhi_vk::transfer::cmd_image_barrier2_ex(
        dev,
        cmd,
        img,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        old_l,
        new_l,
        vk::PipelineStageFlags2::ALL_COMMANDS,
        vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
        dst_stage,
        dst_acc,
    );
}

pub(crate) fn rt_clear(
    view: vk::ImageView,
    rgba: [f32; 4],
) -> vk::RenderingAttachmentInfo<'static> {
    vk::RenderingAttachmentInfo::default()
        .image_view(view)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            color: vk::ClearColorValue { float32: rgba },
        })
}

#[allow(unsafe_code, clippy::too_many_arguments)]
pub(crate) fn record_gbuffer_pass(
    dev: &ash::Device,
    cmd: vk::CommandBuffer,
    targets: &GBufferTargets,
    standard_pipe: &crate::rhi_vk::gbuffer_targets::GBufferPipeline,
    bindless_set: vk::DescriptorSet,
    arena: &crate::rhi_vk::arena::GeometryArena,
    culler: &crate::rhi_vk::indirect::HiZIndirectCuller,
    inst_count: u32,
    gb_pc: &crate::rhi_vk::bindless::GBufferPushConstants,
) {
    let (w, h) = (targets.width, targets.height);
    for img in [
        targets.rt0_albedo.image,
        targets.rt1_material.image,
        targets.rt2_normal.image,
        targets.rt3_velocity.image,
    ] {
        barrier_color(
            dev,
            cmd,
            img,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
        );
    }
    crate::rhi_vk::transfer::cmd_image_barrier2_ex(
        dev,
        cmd,
        targets.depth.image,
        vk::ImageAspectFlags::DEPTH,
        0,
        1,
        0,
        1,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        vk::ImageLayout::UNDEFINED,
        vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
        vk::PipelineStageFlags2::TOP_OF_PIPE,
        vk::AccessFlags2::NONE,
        vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
            | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS,
        vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
    );
    let atts = [
        rt_clear(targets.rt0_albedo.view, [0.05, 0.08, 0.12, 0.0]),
        rt_clear(targets.rt1_material.view, [0.5, 0.0, 0.5, 0.5]),
        rt_clear(targets.rt2_normal.view, [0.5, 1.0, 0.5, 0.0]),
        rt_clear(targets.rt3_velocity.view, [0.0, 0.0, 0.0, 0.0]),
    ];
    let d_att = vk::RenderingAttachmentInfo::default()
        .image_view(targets.depth.view)
        .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 0.0,
                stencil: 0,
            },
        });
    let extent = vk::Extent2D {
        width: w,
        height: h,
    };
    let r_info = vk::RenderingInfo::default()
        .render_area(vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent,
        })
        .layer_count(1)
        .color_attachments(&atts)
        .depth_attachment(&d_att);
    let vp = [vk::Viewport {
        x: 0.0,
        y: 0.0,
        width: w as f32,
        height: h as f32,
        min_depth: 0.0,
        max_depth: 1.0,
    }];
    let sc = [vk::Rect2D {
        offset: vk::Offset2D::default(),
        extent,
    }];
    unsafe {
        dev.cmd_begin_rendering(cmd, &r_info);
        dev.cmd_set_viewport(cmd, 0, &vp);
        dev.cmd_set_scissor(cmd, 0, &sc);
        dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, standard_pipe.pipeline);
        dev.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::GRAPHICS,
            standard_pipe.pipeline_layout,
            0,
            &[bindless_set],
            &[],
        );
        dev.cmd_push_constants(
            cmd,
            standard_pipe.pipeline_layout,
            vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
            0,
            crate::rhi_vk::bindless::as_pod_bytes(std::slice::from_ref(gb_pc)),
        );
        dev.cmd_bind_vertex_buffers(cmd, 0, &[arena.vertex_buffer.buffer], &[0]);
        dev.cmd_bind_index_buffer(cmd, arena.index_buffer.buffer, 0, vk::IndexType::UINT32);
        culler.record_indirect_draw(dev, cmd, inst_count);
        dev.cmd_end_rendering(cmd);
    }
}
