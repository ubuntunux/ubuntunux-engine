//! Resolution-dependent GPU targets for the unified `StoneAge Ultra` `FullGraphicsRuntime`.

use crate::rhi::RenderError;
use crate::rhi_vk::cluster_lights::ClusteredLightsGpu;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::full_gfx_types::{FullGraphicsShaderBlobs, internal_extent_for_scale};
use crate::rhi_vk::full_gfx_ultra_setup::UltraDeferredResources;
use crate::rhi_vk::gbuffer_targets::GBufferTargets;
use crate::rhi_vk::hiz_culler_ultra::HiZCullerUltra;
use crate::rhi_vk::ibl_probe_ultra::UltraIblProbe;
use crate::rhi_vk::ocean_pass::OceanIfftPass;
use crate::rhi_vk::postfx_setup::{Phase7eShaderBlobs, PostFxGpuResources};
use crate::rhi_vk::resources::GpuImage;
use crate::rhi_vk::shadow_pass::ShadowAtlasPass;
use crate::rhi_vk::ss_gi_pass::{write_sampled, write_storage_img};
use ash::vk;

pub(crate) const FULL_GFX_MAX_INSTANCES: usize = 2048;
pub(crate) const FULL_GFX_MAX_DECALS: usize = 64;
pub(crate) const FULL_GFX_MAX_LIGHTS: usize = 256;

pub(crate) struct FullGraphicsTargets {
    pub disp_w: u32,
    pub disp_h: u32,
    pub int_w: u32,
    pub int_h: u32,
    pub culler: HiZCullerUltra,
    pub gbuffer: GBufferTargets,
    pub ocean: OceanIfftPass,
    pub cluster: ClusteredLightsGpu,
    pub ultra: UltraDeferredResources,
    pub fx: PostFxGpuResources,
    pub present_srgb: GpuImage,
    pub history_valid: bool,
    pub luts_baked: bool,
}

impl FullGraphicsTargets {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create(
        ctx: &VkContext,
        disp_w: u32,
        disp_h: u32,
        render_scale: f32,
        bindless_set_layout: vk::DescriptorSetLayout,
        instance_buf: vk::Buffer,
        shadow: &ShadowAtlasPass,
        ibl: &UltraIblProbe,
        sh: &FullGraphicsShaderBlobs,
    ) -> Result<Self, RenderError> {
        let disp_w = disp_w.max(64);
        let disp_h = disp_h.max(64);
        let (int_w, int_h) = internal_extent_for_scale(disp_w, disp_h, render_scale);
        let dev = &ctx.device;

        let culler = HiZCullerUltra::create(
            ctx,
            int_w,
            int_h,
            FULL_GFX_MAX_INSTANCES,
            &sh.minz_spv,
            &sh.cull_spv,
        )?;
        let gbuffer = GBufferTargets::create(ctx, int_w, int_h)?;
        culler.bind_static_descriptors(dev, instance_buf, gbuffer.depth.view);

        let ocean = OceanIfftPass::create(
            ctx,
            int_w,
            int_h,
            bindless_set_layout,
            gbuffer.depth.view,
            ibl.linear_sampler,
            ibl.prefilter.cube_view,
            &sh.fft_ocean_h0_spv,
            &sh.fft_ocean_time_spv,
            &sh.fft_ocean_ifft_spv,
            &sh.fft_ocean_assemble_spv,
            &sh.water_surface,
        )?;

        let p7e = Phase7eShaderBlobs {
            gbuffer_standard: &sh.gbuffer_standard,
            atmo_transmittance_spv: &sh.atmo_transmittance_spv,
            atmo_irradiance_spv: &sh.atmo_irradiance_spv,
            atmo_scattering_spv: &sh.atmo_scattering_spv,
            atmo_sky_composite_spv: &sh.atmo_sky_composite_spv,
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
        let mut fx = PostFxGpuResources::create(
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

        // Recreate hdr_internal & ldr_c with COLOR_ATTACHMENT so HDR FX and 1.0x UI render directly.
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
        let mut old_hdr = std::mem::replace(&mut fx.hdr_internal, new_hdr);
        write_storage_img(dev, fx.sky_stage.desc_set, 8, fx.hdr_internal.view);
        write_sampled(
            dev,
            fx.taau_stage.desc_set,
            0,
            fx.linear_sampler,
            fx.hdr_internal.view,
        );
        old_hdr.destroy(dev);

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
        let mut old_ldr = std::mem::replace(&mut fx.ldr_c, new_ldr);
        write_storage_img(dev, fx.retro_stage.desc_set, 1, fx.ldr_c.view);
        old_ldr.destroy(dev);

        // We need light_ssbo buffer to create ClusteredLightsGpu; create UltraDeferredResources first
        // via placeholder? Better: allocate light_ssbo in UltraDeferredResources OR pass a callback.
        // Cleanest: create a tiny Cluster placeholder? No! Let's create light_ssbo right here? No,
        // ClusteredLightsGpu::create binds light_ssbo; UltraDeferredResources binds cluster.counts/indices.
        // Let's write a helper `rebind_cluster` or pass `light_ssbo` after creating `cluster`.
        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let dummy_light_buf = crate::rhi_vk::resources::GpuBuffer::create(
            ctx,
            16,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host,
        )?;
        let cluster =
            ClusteredLightsGpu::create(ctx, dummy_light_buf.buffer, &sh.cluster_cull_spv)?;
        let ultra = UltraDeferredResources::create(
            ctx,
            int_w,
            int_h,
            FULL_GFX_MAX_DECALS,
            FULL_GFX_MAX_LIGHTS,
            &gbuffer,
            &culler,
            shadow,
            ibl,
            &cluster,
            &ocean,
            &fx,
            sh,
        )?;
        crate::rhi_vk::ss_gi_pass::write_ssbo(
            dev,
            cluster.stage.desc_set,
            1,
            ultra.light_ssbo.buffer,
        );
        let mut dummy_light_buf = dummy_light_buf;
        dummy_light_buf.destroy(dev);

        ibl.bind_atmosphere_luts(
            dev,
            ultra.linear_sampler,
            fx.trans_lut.view,
            fx.irr_lut.view,
            fx.scat_lut.view,
            ultra.multiscatter_lut.view,
        );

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
            ocean,
            cluster,
            ultra,
            fx,
            present_srgb,
            history_valid: false,
            luts_baked: false,
        })
    }

    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        self.present_srgb.destroy(dev);
        self.ultra.destroy(dev);
        self.cluster.destroy(dev);
        self.fx.destroy(dev);
        self.ocean.destroy(dev);
        self.gbuffer.destroy(dev);
        self.culler.destroy(dev);
    }
}
