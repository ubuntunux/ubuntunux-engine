//! Resolution-dependent GPU targets, Froxel 3D fog, and deferred-atmosphere composite
//! setup for `FullGraphicsRuntime`.

use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_lighting::Phase7cShaderBlobs;
use crate::rhi_vk::deferred_setup::DeferredComputeResources;
use crate::rhi_vk::env_scene_setup::FogLightGpu;
use crate::rhi_vk::full_gfx_types::{FullGraphicsShaderBlobs, internal_extent_for};
use crate::rhi_vk::gbuffer_targets::GBufferTargets;
use crate::rhi_vk::ibl_probe::DynamicCubemapIbl;
use crate::rhi_vk::indirect::HiZIndirectCuller;
use crate::rhi_vk::postfx_setup::{Phase7eShaderBlobs, PostFxGpuResources};
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::ss_gi_pass::{
    ComputeStage, write_sampled, write_ssbo, write_storage_img, write_ubo,
};
use crate::rhi_vk::volume_image::GpuImage3D;
use ash::vk;

pub(crate) const FULL_GFX_MAX_INSTANCES: usize = 512;
pub(crate) const FULL_GFX_MAX_DECALS: usize = 32;
pub(crate) const FULL_GFX_MAX_LIGHTS: usize = 64;

pub(crate) struct FullGraphicsTargets {
    pub disp_w: u32,
    pub disp_h: u32,
    pub int_w: u32,
    pub int_h: u32,
    pub culler: HiZIndirectCuller,
    pub gbuffer: GBufferTargets,
    pub deferred: DeferredComputeResources,
    pub fx: PostFxGpuResources,
    pub froxel_pool: vk::DescriptorPool,
    pub froxel_raw: GpuImage3D,
    pub froxel_integrated: GpuImage3D,
    pub fog_lights_ssbo: GpuBuffer,
    pub frox_inj_stage: ComputeStage,
    pub frox_int_stage: ComputeStage,
    pub atmo_comp_stage: ComputeStage,
    /// SRGB staging copy image to avoid double-gamma when blitting `fx.ldr_c` (`UNORM`) to `*_SRGB` swapchains.
    pub present_srgb: GpuImage,
    pub history_valid: bool,
    pub luts_baked: bool,
}

impl FullGraphicsTargets {
    #[allow(unsafe_code)]
    pub(crate) fn create(
        ctx: &VkContext,
        disp_w: u32,
        disp_h: u32,
        ibl: &DynamicCubemapIbl,
        sh: &FullGraphicsShaderBlobs,
    ) -> Result<Self, RenderError> {
        let disp_w = disp_w.max(64);
        let disp_h = disp_h.max(64);
        let (int_w, int_h) = internal_extent_for(disp_w, disp_h);
        let dev = &ctx.device;

        let culler = HiZIndirectCuller::create(
            ctx,
            int_w,
            int_h,
            FULL_GFX_MAX_INSTANCES,
            &sh.minz_spv,
            "main",
            &sh.cull_spv,
            "main",
        )?;
        let gbuffer = GBufferTargets::create(ctx, int_w, int_h)?;

        let p7c = Phase7cShaderBlobs {
            gbuffer_standard: &sh.gbuffer_standard,
            minz_spv: &sh.minz_spv,
            cull_spv: &sh.cull_spv,
            decal_spv: &sh.decal_spv,
            gtao_spv: &sh.gtao_spv,
            ssr_spv: &sh.ssr_spv,
            ssgi_spv: &sh.ssgi_spv,
            blend_cube_spv: &sh.blend_cube_spv,
            convolve_cube_spv: &sh.convolve_cube_spv,
            prefilter_cube_spv: &sh.prefilter_cube_spv,
            deferred_lit_spv: &sh.deferred_lit_hdr_spv,
        };
        let deferred = DeferredComputeResources::create_with_lit_format(
            ctx,
            int_w,
            int_h,
            FULL_GFX_MAX_DECALS,
            FULL_GFX_MAX_LIGHTS,
            &gbuffer,
            ibl,
            &p7c,
            vk::Format::R16G16B16A16_SFLOAT,
        )?;

        let p7e = Phase7eShaderBlobs {
            gbuffer_standard: &sh.gbuffer_standard,
            atmo_transmittance_spv: &sh.atmo_transmittance_spv,
            atmo_irradiance_spv: &sh.atmo_irradiance_spv,
            atmo_scattering_spv: &sh.atmo_scattering_spv,
            atmo_sky_composite_spv: &sh.atmo_deferred_composite_spv,
            taau_spv: &sh.taau_spv,
            rcas_spv: &sh.rcas_spv,
            motion_blur_spv: &sh.motion_blur_spv,
            bokeh_dof_spv: &sh.bokeh_dof_spv,
            bloom_spv: &sh.bloom_spv,
            god_rays_spv: &sh.god_rays_spv,
            auto_exposure_spv: &sh.auto_exposure_spv,
            tonemap_grade_spv: &sh.tonemap_grade_spv,
            outline_spv: &sh.outline_spv,
            retro_spv: &sh.retro_spv,
        };
        let fx = PostFxGpuResources::create(
            ctx,
            disp_w,
            disp_h,
            int_w,
            int_h,
            gbuffer.depth.view,
            gbuffer.rt0_albedo.view,
            gbuffer.rt2_normal.view,
            gbuffer.rt3_velocity.view,
            &p7e,
        )?;

        let froxel_pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(4)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::UNIFORM_BUFFER,
                            descriptor_count: 2,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_BUFFER,
                            descriptor_count: 2,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 10,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_IMAGE,
                            descriptor_count: 4,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let u_lut = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC;
        let froxel_raw = GpuImage3D::create(ctx, 80, 45, 32, u_lut)?;
        let froxel_integrated = GpuImage3D::create(ctx, 80, 45, 32, u_lut)?;
        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let fog_lights_ssbo = GpuBuffer::create(
            ctx,
            (16 * std::mem::size_of::<FogLightGpu>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host,
        )?;

        use vk::DescriptorType as DT;
        let frox_inj_stage = ComputeStage::create(
            dev,
            froxel_pool,
            &[(0, DT::STORAGE_BUFFER), (1, DT::STORAGE_IMAGE)],
            64,
            &sh.froxel_inject_spv,
            "main",
        )?;
        write_ssbo(dev, frox_inj_stage.desc_set, 0, fog_lights_ssbo.buffer);
        write_storage_img(dev, frox_inj_stage.desc_set, 1, froxel_raw.view);

        let frox_int_stage = ComputeStage::create(
            dev,
            froxel_pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            16,
            &sh.froxel_integrate_spv,
            "main",
        )?;
        write_sampled(
            dev,
            frox_int_stage.desc_set,
            0,
            fx.linear_sampler,
            froxel_raw.view,
        );
        write_storage_img(dev, frox_int_stage.desc_set, 1, froxel_integrated.view);

        let atmo_comp_stage = ComputeStage::create(
            dev,
            froxel_pool,
            &[
                (0, DT::UNIFORM_BUFFER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::COMBINED_IMAGE_SAMPLER),
                (4, DT::COMBINED_IMAGE_SAMPLER),
                (5, DT::COMBINED_IMAGE_SAMPLER),
                (6, DT::COMBINED_IMAGE_SAMPLER),
                (7, DT::COMBINED_IMAGE_SAMPLER),
                (8, DT::STORAGE_IMAGE),
            ],
            0,
            &sh.atmo_deferred_composite_spv,
            "main",
        )?;
        write_ubo(dev, atmo_comp_stage.desc_set, 0, fx.sky_ubo.buffer);
        write_sampled(
            dev,
            atmo_comp_stage.desc_set,
            1,
            fx.linear_sampler,
            fx.trans_lut.view,
        );
        write_sampled(
            dev,
            atmo_comp_stage.desc_set,
            2,
            fx.linear_sampler,
            fx.irr_lut.view,
        );
        write_sampled(
            dev,
            atmo_comp_stage.desc_set,
            3,
            fx.linear_sampler,
            fx.scat_lut.view,
        );
        write_sampled(
            dev,
            atmo_comp_stage.desc_set,
            4,
            fx.linear_sampler,
            froxel_integrated.view,
        );
        write_sampled(
            dev,
            atmo_comp_stage.desc_set,
            5,
            fx.nearest_sampler,
            gbuffer.depth.view,
        );
        write_sampled(
            dev,
            atmo_comp_stage.desc_set,
            6,
            fx.nearest_sampler,
            deferred.lit_img.view,
        );
        write_sampled(
            dev,
            atmo_comp_stage.desc_set,
            7,
            fx.nearest_sampler,
            gbuffer.rt2_normal.view,
        );
        write_storage_img(dev, atmo_comp_stage.desc_set, 8, fx.hdr_internal.view);

        // `fx.hdr_internal` also serves as color attachment for HDR translucent particles/ribbons;
        // `PostFxGpuResources::create` already includes STORAGE | SAMPLED | TRANSFER_SRC | TRANSFER_DST.
        // We recreate it with COLOR_ATTACHMENT included so DynamicRendering passes VVL cleanly.
        let mut fx = fx;
        let hdr_u = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        let new_hdr = GpuImage::create_2d(
            ctx,
            int_w,
            int_h,
            1,
            vk::Format::R16G16B16A16_SFLOAT,
            hdr_u,
            vk::ImageAspectFlags::COLOR,
        )?;
        let old_hdr = std::mem::replace(&mut fx.hdr_internal, new_hdr);
        write_storage_img(dev, atmo_comp_stage.desc_set, 8, fx.hdr_internal.view);
        write_storage_img(dev, fx.sky_stage.desc_set, 8, fx.hdr_internal.view);
        write_sampled(
            dev,
            fx.taau_stage.desc_set,
            0,
            fx.linear_sampler,
            fx.hdr_internal.view,
        );
        let mut old_hdr = old_hdr;
        old_hdr.destroy(dev);

        // Similarly ensure `fx.ldr_c` has COLOR_ATTACHMENT so native 1.0x UI/DebugWire renders directly into it.
        let ldr_u = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        let new_ldr = GpuImage::create_2d(
            ctx,
            disp_w,
            disp_h,
            1,
            vk::Format::R8G8B8A8_UNORM,
            ldr_u,
            vk::ImageAspectFlags::COLOR,
        )?;
        let old_ldr = std::mem::replace(&mut fx.ldr_c, new_ldr);
        write_storage_img(dev, fx.retro_stage.desc_set, 1, fx.ldr_c.view);
        let mut old_ldr = old_ldr;
        old_ldr.destroy(dev);

        let present_srgb = GpuImage::create_2d(
            ctx,
            disp_w,
            disp_h,
            1,
            vk::Format::R8G8B8A8_SRGB,
            vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageAspectFlags::COLOR,
        )?;

        Ok(Self {
            disp_w,
            disp_h,
            int_w,
            int_h,
            culler,
            gbuffer,
            deferred,
            fx,
            froxel_pool,
            froxel_raw,
            froxel_integrated,
            fog_lights_ssbo,
            frox_inj_stage,
            frox_int_stage,
            atmo_comp_stage,
            present_srgb,
            history_valid: false,
            luts_baked: false,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        self.present_srgb.destroy(dev);
        self.atmo_comp_stage.destroy(dev);
        self.frox_int_stage.destroy(dev);
        self.frox_inj_stage.destroy(dev);
        self.fog_lights_ssbo.destroy(dev);
        self.froxel_integrated.destroy(dev);
        self.froxel_raw.destroy(dev);
        unsafe {
            if self.froxel_pool != vk::DescriptorPool::null() {
                dev.destroy_descriptor_pool(self.froxel_pool, None);
                self.froxel_pool = vk::DescriptorPool::null();
            }
        }
        self.fx.destroy(dev);
        self.deferred.destroy(dev);
        self.gbuffer.destroy(dev);
        self.culler.destroy(dev);
    }
}
