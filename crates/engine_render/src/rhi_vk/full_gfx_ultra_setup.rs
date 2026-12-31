//! Ultra deferred GPU resource container, temporal histories, 8 Color Grading LUTs, and cleanup.

use crate::passes::{ColorGradeLutPreset, DeferredDecalGpu, DeferredLightingUniform, LightDataGpu};
use crate::rhi::RenderError;
use crate::rhi_vk::cluster_lights::ClusteredLightsGpu;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::deferred_setup::GiCameraUbo;
use crate::rhi_vk::env_scene_setup::FogLightGpu;
use crate::rhi_vk::full_gfx_types::FullGraphicsShaderBlobs;
use crate::rhi_vk::full_gfx_ultra_stages::{
    UltraSamplers, build_core_stages, build_env_and_aov_stages,
};
use crate::rhi_vk::gbuffer_targets::GBufferTargets;
use crate::rhi_vk::hiz_culler_ultra::HiZCullerUltra;
use crate::rhi_vk::ibl_probe_ultra::UltraIblProbe;
use crate::rhi_vk::ocean_pass::OceanIfftPass;
use crate::rhi_vk::postfx_lut::upload_lut32;
use crate::rhi_vk::postfx_setup::PostFxGpuResources;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::shadow_pass::ShadowAtlasPass;
use crate::rhi_vk::ss_gi_pass::{ComputeStage, write_sampled_with_layout};
use crate::rhi_vk::volume_image::GpuImage3D;
use ash::vk;

pub(crate) const SCENE_HDR_MIPS: u32 = 5;
pub(crate) const FROXEL_W: u32 = 160;
pub(crate) const FROXEL_H: u32 = 90;
pub(crate) const FROXEL_D: u32 = 64;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct UltraLightParamsGpu {
    pub style_flags: [f32; 4],
    pub ocean_caustics: [f32; 4],
    pub cluster_z: [f32; 4],
    pub cam_world_pos: [f32; 4],
    pub weather_params: [f32; 4],
    pub ground_bounce_sky: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<UltraLightParamsGpu>() == 96);

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct CelestialEnvPc {
    pub moon_phase: f32,
    pub eclipse_progress: f32,
    pub eclipse_totality: f32,
    pub cloud_coverage_override: f32,
    pub fog_tint_start: [f32; 4],
    pub weather_wind: [f32; 4],
    pub ground_bounce_flags: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<CelestialEnvPc>() == 64);

pub(crate) struct UltraDeferredResources {
    pub pool: vk::DescriptorPool,
    pub nearest_sampler: vk::Sampler,
    pub linear_sampler: vk::Sampler,
    pub mip_sampler: vk::Sampler,
    pub wrap_sampler: vk::Sampler,
    pub decal_cam_ubo: GpuBuffer,
    pub decal_ssbo: GpuBuffer,
    pub gi_cam_ubo: GpuBuffer,
    pub lit_ubo: GpuBuffer,
    pub light_ssbo: GpuBuffer,
    pub ultra_params_ubo: GpuBuffer,
    pub fog_lights_ssbo: GpuBuffer,
    pub gtao_img: GpuImage,
    pub ssr_img: GpuImage,
    pub ssr_history: GpuImage,
    pub ssgi_img: GpuImage,
    pub ssgi_history: GpuImage,
    pub lit_img: GpuImage,
    pub prev_scene_hdr: GpuImage,
    pub prev_scene_mip_views: Vec<vk::ImageView>,
    pub multiscatter_lut: GpuImage,
    pub cloud_noise_3d: GpuImage3D,
    pub moon_tex: GpuImage,
    pub milky_way_tex: GpuImage,
    pub precomp_trans_lut: Option<GpuImage>,
    pub precomp_irr_lut: Option<GpuImage>,
    pub precomp_scat_lut: Option<GpuImage3D>,
    pub cloud_noise_from_dds: bool,
    pub atmo_luts_from_dds: bool,
    pub froxel_raw: GpuImage3D,
    pub froxel_integrated: GpuImage3D,
    pub froxel_history: GpuImage3D,
    pub decal_stage: ComputeStage,
    pub gtao_stage: ComputeStage,
    pub ssr_stage: ComputeStage,
    pub ssgi_stage: ComputeStage,
    pub lit_stage: ComputeStage,
    pub multiscatter_stage: ComputeStage,
    pub cloud_noise_stage: ComputeStage,
    pub frox_inj_stage: ComputeStage,
    pub frox_int_stage: ComputeStage,
    pub atmo_comp_stage: ComputeStage,
    pub scene_mip_stages: Vec<ComputeStage>,
    pub aov_stage: ComputeStage,
    pub lut_images: Vec<GpuImage3D>,
    pub active_lut: ColorGradeLutPreset,
}

impl UltraDeferredResources {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create(
        ctx: &VkContext,
        int_w: u32,
        int_h: u32,
        max_decals: usize,
        max_lights: usize,
        gbuffer: &GBufferTargets,
        culler: &HiZCullerUltra,
        shadow: &ShadowAtlasPass,
        ibl: &UltraIblProbe,
        cluster: &ClusteredLightsGpu,
        ocean: &OceanIfftPass,
        fx: &PostFxGpuResources,
        sh: &FullGraphicsShaderBlobs,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let mk_sampler = |filter: vk::Filter, max_lod: f32, wrap: vk::SamplerAddressMode| {
            unsafe {
                dev.create_sampler(
                    &vk::SamplerCreateInfo::default()
                        .mag_filter(filter)
                        .min_filter(filter)
                        .mipmap_mode(if filter == vk::Filter::LINEAR {
                            vk::SamplerMipmapMode::LINEAR
                        } else {
                            vk::SamplerMipmapMode::NEAREST
                        })
                        .max_lod(max_lod)
                        .address_mode_u(wrap)
                        .address_mode_v(wrap)
                        .address_mode_w(wrap),
                    None,
                )
            }
            .map_err(|e| RenderError::Vulkan(e.to_string()))
        };
        let nearest_sampler = mk_sampler(
            vk::Filter::NEAREST,
            0.0,
            vk::SamplerAddressMode::CLAMP_TO_EDGE,
        )?;
        let linear_sampler = mk_sampler(
            vk::Filter::LINEAR,
            0.0,
            vk::SamplerAddressMode::CLAMP_TO_EDGE,
        )?;
        let mip_sampler = mk_sampler(
            vk::Filter::LINEAR,
            (SCENE_HDR_MIPS - 1) as f32,
            vk::SamplerAddressMode::CLAMP_TO_EDGE,
        )?;
        let wrap_sampler = mk_sampler(vk::Filter::LINEAR, 0.0, vk::SamplerAddressMode::REPEAT)?;
        let smp = UltraSamplers {
            nearest: nearest_sampler,
            linear: linear_sampler,
            mip: mip_sampler,
            wrap: wrap_sampler,
        };

        use vk::DescriptorType as DT;
        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(20)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: DT::UNIFORM_BUFFER,
                            descriptor_count: 16,
                        },
                        vk::DescriptorPoolSize {
                            ty: DT::STORAGE_BUFFER,
                            descriptor_count: 12,
                        },
                        vk::DescriptorPoolSize {
                            ty: DT::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 96,
                        },
                        vk::DescriptorPoolSize {
                            ty: DT::STORAGE_IMAGE,
                            descriptor_count: 24,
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
            (max_decals * std::mem::size_of::<DeferredDecalGpu>()) as u64,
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
            (max_lights * std::mem::size_of::<LightDataGpu>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host,
        )?;
        let ultra_params_ubo = GpuBuffer::create(
            ctx,
            std::mem::size_of::<UltraLightParamsGpu>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            host,
        )?;
        let fog_lights_ssbo = GpuBuffer::create(
            ctx,
            (16 * std::mem::size_of::<FogLightGpu>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host,
        )?;

        let rw_u = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        let hdr_u = rw_u | vk::ImageUsageFlags::COLOR_ATTACHMENT;
        let asp = vk::ImageAspectFlags::COLOR;
        let f16 = vk::Format::R16G16B16A16_SFLOAT;
        let u8f = vk::Format::R8G8B8A8_UNORM;

        let gtao_img = GpuImage::create_2d(ctx, int_w, int_h, 1, u8f, rw_u, asp)?;
        let ssr_img = GpuImage::create_2d(ctx, int_w, int_h, 1, f16, rw_u, asp)?;
        let ssr_history = GpuImage::create_2d(ctx, int_w, int_h, 1, f16, rw_u, asp)?;
        let ssgi_img = GpuImage::create_2d(ctx, int_w, int_h, 1, f16, rw_u, asp)?;
        let ssgi_history = GpuImage::create_2d(ctx, int_w, int_h, 1, f16, rw_u, asp)?;
        let lit_img = GpuImage::create_2d(ctx, int_w, int_h, 1, f16, hdr_u, asp)?;
        let prev_scene_hdr =
            GpuImage::create_2d(ctx, int_w, int_h, SCENE_HDR_MIPS, f16, rw_u, asp)?;
        let mut prev_scene_mip_views = Vec::with_capacity(SCENE_HDR_MIPS as usize);
        for m in 0..SCENE_HDR_MIPS {
            let v = unsafe {
                dev.create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(prev_scene_hdr.image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(f16)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: asp,
                            base_mip_level: m,
                            level_count: 1,
                            base_array_layer: 0,
                            layer_count: 1,
                        }),
                    None,
                )
            }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;
            prev_scene_mip_views.push(v);
        }

        let multiscatter_lut = GpuImage::create_2d(ctx, 32, 32, 1, f16, rw_u, asp)?;
        let cloud_noise_3d = GpuImage3D::create_with_format(ctx, 32, 32, 32, u8f, rw_u)?;
        let moon_tex = GpuImage::upload_texture(
            ctx,
            &crate::procedural::build_solid_rgba_texture([220, 224, 236, 255]),
        )?;
        let milky_way_tex = GpuImage::upload_texture(
            ctx,
            &crate::procedural::build_solid_rgba_texture([0, 0, 0, 255]),
        )?;
        let froxel_raw = GpuImage3D::create(ctx, FROXEL_W, FROXEL_H, FROXEL_D, rw_u)?;
        let froxel_integrated = GpuImage3D::create(ctx, FROXEL_W, FROXEL_H, FROXEL_D, rw_u)?;
        let froxel_history = GpuImage3D::create(ctx, FROXEL_W, FROXEL_H, FROXEL_D, rw_u)?;

        let core = build_core_stages(
            dev,
            pool,
            &smp,
            &decal_cam_ubo,
            &decal_ssbo,
            &gi_cam_ubo,
            &lit_ubo,
            &light_ssbo,
            &ultra_params_ubo,
            gbuffer,
            &gtao_img,
            &ssr_img,
            &ssr_history,
            &ssgi_img,
            &ssgi_history,
            &lit_img,
            &prev_scene_hdr,
            shadow,
            ibl,
            cluster,
            sh,
        )?;
        let env = build_env_and_aov_stages(
            dev,
            pool,
            &smp,
            &gi_cam_ubo,
            &fog_lights_ssbo,
            gbuffer,
            culler,
            shadow,
            ocean,
            fx,
            &gtao_img,
            &ssr_img,
            &ssgi_img,
            &lit_img,
            &prev_scene_mip_views,
            &multiscatter_lut,
            &cloud_noise_3d,
            &moon_tex,
            &milky_way_tex,
            &froxel_raw,
            &froxel_integrated,
            &froxel_history,
            sh,
        )?;

        let mut lut_images = Vec::with_capacity(ColorGradeLutPreset::ALL.len());
        for preset in ColorGradeLutPreset::ALL {
            lut_images.push(upload_lut32(ctx, preset)?);
        }

        Ok(Self {
            pool,
            nearest_sampler,
            linear_sampler,
            mip_sampler,
            wrap_sampler,
            decal_cam_ubo,
            decal_ssbo,
            gi_cam_ubo,
            lit_ubo,
            light_ssbo,
            ultra_params_ubo,
            fog_lights_ssbo,
            gtao_img,
            ssr_img,
            ssr_history,
            ssgi_img,
            ssgi_history,
            lit_img,
            prev_scene_hdr,
            prev_scene_mip_views,
            multiscatter_lut,
            cloud_noise_3d,
            moon_tex,
            milky_way_tex,
            precomp_trans_lut: None,
            precomp_irr_lut: None,
            precomp_scat_lut: None,
            cloud_noise_from_dds: false,
            atmo_luts_from_dds: false,
            froxel_raw,
            froxel_integrated,
            froxel_history,
            decal_stage: core.decal_stage,
            gtao_stage: core.gtao_stage,
            ssr_stage: core.ssr_stage,
            ssgi_stage: core.ssgi_stage,
            lit_stage: core.lit_stage,
            multiscatter_stage: env.multiscatter_stage,
            cloud_noise_stage: env.cloud_noise_stage,
            frox_inj_stage: env.frox_inj_stage,
            frox_int_stage: env.frox_int_stage,
            atmo_comp_stage: env.atmo_comp_stage,
            scene_mip_stages: env.scene_mip_stages,
            aov_stage: env.aov_stage,
            lut_images,
            active_lut: ColorGradeLutPreset::Neutral,
        })
    }

    pub(crate) fn select_lut(
        &mut self,
        dev: &ash::Device,
        fx: &PostFxGpuResources,
        preset: ColorGradeLutPreset,
    ) {
        if self.active_lut == preset {
            return;
        }
        if let Some(idx) = ColorGradeLutPreset::ALL.iter().position(|&p| p == preset)
            && let Some(img) = self.lut_images.get(idx)
        {
            write_sampled_with_layout(
                dev,
                fx.tone_warm_stage.desc_set,
                3,
                fx.linear_sampler,
                img.view,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            );
            self.active_lut = preset;
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        for lut in &mut self.lut_images {
            lut.destroy(dev);
        }
        self.lut_images.clear();
        self.aov_stage.destroy(dev);
        for st in &mut self.scene_mip_stages {
            st.destroy(dev);
        }
        self.scene_mip_stages.clear();
        for st in [
            &mut self.atmo_comp_stage,
            &mut self.frox_int_stage,
            &mut self.frox_inj_stage,
            &mut self.cloud_noise_stage,
            &mut self.multiscatter_stage,
            &mut self.lit_stage,
            &mut self.ssgi_stage,
            &mut self.ssr_stage,
            &mut self.gtao_stage,
            &mut self.decal_stage,
        ] {
            st.destroy(dev);
        }
        self.froxel_history.destroy(dev);
        self.froxel_integrated.destroy(dev);
        self.froxel_raw.destroy(dev);
        if let Some(mut s) = self.precomp_scat_lut.take() {
            s.destroy(dev);
        }
        if let Some(mut i) = self.precomp_irr_lut.take() {
            i.destroy(dev);
        }
        if let Some(mut t) = self.precomp_trans_lut.take() {
            t.destroy(dev);
        }
        self.milky_way_tex.destroy(dev);
        self.moon_tex.destroy(dev);
        self.cloud_noise_3d.destroy(dev);
        self.multiscatter_lut.destroy(dev);
        for v in self.prev_scene_mip_views.drain(..) {
            unsafe { dev.destroy_image_view(v, None) };
        }
        self.prev_scene_hdr.destroy(dev);
        self.lit_img.destroy(dev);
        self.ssgi_history.destroy(dev);
        self.ssgi_img.destroy(dev);
        self.ssr_history.destroy(dev);
        self.ssr_img.destroy(dev);
        self.gtao_img.destroy(dev);
        for b in [
            &mut self.fog_lights_ssbo,
            &mut self.ultra_params_ubo,
            &mut self.light_ssbo,
            &mut self.lit_ubo,
            &mut self.gi_cam_ubo,
            &mut self.decal_ssbo,
            &mut self.decal_cam_ubo,
        ] {
            b.destroy(dev);
        }
        unsafe {
            dev.destroy_sampler(self.wrap_sampler, None);
            dev.destroy_sampler(self.mip_sampler, None);
            dev.destroy_sampler(self.linear_sampler, None);
            dev.destroy_sampler(self.nearest_sampler, None);
            dev.destroy_descriptor_pool(self.pool, None);
        }
    }
}
