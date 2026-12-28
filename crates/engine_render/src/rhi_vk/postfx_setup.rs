//! GPU resources, compute stages, `32³` color-grading LUTs, and bloom chain setup (`Phase 7-E`).

use crate::passes::ColorGradeLutPreset;
use crate::rhi::{RenderError, ShaderBinaryPair};
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::postfx_lut::{make_postfx_sampler as make_sampler, upload_lut32};
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::ss_gi_pass::{
    ComputeStage, write_sampled, write_sampled_with_layout, write_ssbo, write_storage_img,
    write_ubo,
};
use crate::rhi_vk::volume_image::GpuImage3D;
use ash::vk;

pub struct Phase7eShaderBlobs<'a> {
    pub gbuffer_standard: &'a ShaderBinaryPair,
    pub atmo_transmittance_spv: &'a [u32],
    pub atmo_irradiance_spv: &'a [u32],
    pub atmo_scattering_spv: &'a [u32],
    pub atmo_sky_composite_spv: &'a [u32],
    pub taau_spv: &'a [u32],
    pub rcas_spv: &'a [u32],
    pub motion_blur_spv: &'a [u32],
    pub bokeh_dof_spv: &'a [u32],
    pub bloom_spv: &'a [u32],
    pub god_rays_spv: &'a [u32],
    pub auto_exposure_spv: &'a [u32],
    pub tonemap_grade_spv: &'a [u32],
    pub outline_spv: &'a [u32],
    pub retro_spv: &'a [u32],
}

pub(crate) struct PostFxGpuResources {
    pub pool: vk::DescriptorPool,
    pub linear_sampler: vk::Sampler,
    pub nearest_sampler: vk::Sampler,
    pub trans_lut: GpuImage,
    pub irr_lut: GpuImage,
    pub scat_lut: GpuImage3D,
    pub dummy_froxel: GpuImage3D,
    pub sky_ubo: GpuBuffer,
    pub exposure_ssbo: GpuBuffer,
    pub lut_neutral: GpuImage3D,
    pub lut_warm: GpuImage3D,
    pub hdr_internal: GpuImage,
    pub hdr_disp_a: GpuImage,
    pub hdr_disp_b: GpuImage,
    pub hdr_history: GpuImage,
    pub bloom_m0: GpuImage,
    pub bloom_m1: GpuImage,
    pub bloom_m2: GpuImage,
    pub god_rays_img: GpuImage,
    pub ldr_a: GpuImage,
    pub ldr_b: GpuImage,
    pub ldr_c: GpuImage,
    pub trans_stage: ComputeStage,
    pub irr_stage: ComputeStage,
    pub scat_stage: ComputeStage,
    pub sky_stage: ComputeStage,
    pub taau_stage: ComputeStage,
    pub rcas_stage: ComputeStage,
    pub mblur_stage: ComputeStage,
    pub dof_stage: ComputeStage,
    pub bloom_pre_stage: ComputeStage,
    pub bloom_down1_stage: ComputeStage,
    pub bloom_down2_stage: ComputeStage,
    pub bloom_up1_stage: ComputeStage,
    pub bloom_up0_stage: ComputeStage,
    pub rays_stage: ComputeStage,
    pub exp_stage: ComputeStage,
    pub tone_neutral_stage: ComputeStage,
    pub tone_warm_stage: ComputeStage,
    pub outline_stage: ComputeStage,
    pub retro_stage: ComputeStage,
}

impl PostFxGpuResources {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create(
        ctx: &VkContext,
        disp_w: u32,
        disp_h: u32,
        int_w: u32,
        int_h: u32,
        depth_view: vk::ImageView,
        albedo_view: vk::ImageView,
        normal_view: vk::ImageView,
        vel_view: vk::ImageView,
        sh: &Phase7eShaderBlobs<'_>,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let linear_sampler = make_sampler(dev, vk::Filter::LINEAR)?;
        let nearest_sampler = make_sampler(dev, vk::Filter::NEAREST)?;
        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(24)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::UNIFORM_BUFFER,
                            descriptor_count: 4,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_BUFFER,
                            descriptor_count: 8,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 64,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_IMAGE,
                            descriptor_count: 32,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let u_rw = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        let f16 = vk::Format::R16G16B16A16_SFLOAT;
        let u8f = vk::Format::R8G8B8A8_UNORM;
        let asp = vk::ImageAspectFlags::COLOR;

        let trans_lut = GpuImage::create_2d(ctx, 256, 64, 1, f16, u_rw, asp)?;
        let irr_lut = GpuImage::create_2d(ctx, 64, 16, 1, f16, u_rw, asp)?;
        let scat_lut = GpuImage3D::create(ctx, 32, 32, 32, u_rw)?;
        let dummy_froxel = GpuImage3D::create(ctx, 4, 4, 4, u_rw)?;
        let lut_neutral = upload_lut32(ctx, ColorGradeLutPreset::Neutral)?;
        let lut_warm = upload_lut32(ctx, ColorGradeLutPreset::WarmCinematic)?;

        let hdr_internal = GpuImage::create_2d(ctx, int_w, int_h, 1, f16, u_rw, asp)?;
        let hdr_disp_a = GpuImage::create_2d(ctx, disp_w, disp_h, 1, f16, u_rw, asp)?;
        let hdr_disp_b = GpuImage::create_2d(ctx, disp_w, disp_h, 1, f16, u_rw, asp)?;
        let hdr_history = GpuImage::create_2d(ctx, disp_w, disp_h, 1, f16, u_rw, asp)?;
        let bloom_m0 = GpuImage::create_2d(ctx, disp_w / 2, disp_h / 2, 1, f16, u_rw, asp)?;
        let bloom_m1 = GpuImage::create_2d(ctx, disp_w / 4, disp_h / 4, 1, f16, u_rw, asp)?;
        let bloom_m2 = GpuImage::create_2d(ctx, disp_w / 8, disp_h / 8, 1, f16, u_rw, asp)?;
        let god_rays_img = GpuImage::create_2d(ctx, disp_w / 2, disp_h / 2, 1, f16, u_rw, asp)?;
        let ldr_a = GpuImage::create_2d(ctx, disp_w, disp_h, 1, u8f, u_rw, asp)?;
        let ldr_b = GpuImage::create_2d(ctx, disp_w, disp_h, 1, u8f, u_rw, asp)?;
        let ldr_c = GpuImage::create_2d(ctx, disp_w, disp_h, 1, u8f, u_rw, asp)?;

        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let sky_ubo = GpuBuffer::create(ctx, 144, vk::BufferUsageFlags::UNIFORM_BUFFER, host)?;
        let exposure_ssbo = GpuBuffer::create(ctx, 16, vk::BufferUsageFlags::STORAGE_BUFFER, host)?;
        exposure_ssbo.write_bytes(dev, as_pod_bytes(&[0.5_f32, 1.0, 1.0, 0.0]))?;

        use vk::DescriptorType as DT;
        let trans_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::STORAGE_IMAGE)],
            48,
            sh.atmo_transmittance_spv,
            "main",
        )?;
        write_storage_img(dev, trans_stage.desc_set, 0, trans_lut.view);
        let irr_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            32,
            sh.atmo_irradiance_spv,
            "main",
        )?;
        write_sampled(dev, irr_stage.desc_set, 0, linear_sampler, trans_lut.view);
        write_storage_img(dev, irr_stage.desc_set, 1, irr_lut.view);
        let scat_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::COMBINED_IMAGE_SAMPLER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::STORAGE_IMAGE),
            ],
            48,
            sh.atmo_scattering_spv,
            "main",
        )?;
        write_sampled(dev, scat_stage.desc_set, 0, linear_sampler, trans_lut.view);
        write_sampled(dev, scat_stage.desc_set, 1, linear_sampler, irr_lut.view);
        write_storage_img(dev, scat_stage.desc_set, 2, scat_lut.view);
        let sky_stage = ComputeStage::create(
            dev,
            pool,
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
            sh.atmo_sky_composite_spv,
            "main",
        )?;
        write_ubo(dev, sky_stage.desc_set, 0, sky_ubo.buffer);
        write_sampled(dev, sky_stage.desc_set, 1, linear_sampler, trans_lut.view);
        write_sampled(dev, sky_stage.desc_set, 2, linear_sampler, irr_lut.view);
        write_sampled(dev, sky_stage.desc_set, 3, linear_sampler, scat_lut.view);
        write_sampled(
            dev,
            sky_stage.desc_set,
            4,
            linear_sampler,
            dummy_froxel.view,
        );
        write_sampled(dev, sky_stage.desc_set, 5, nearest_sampler, depth_view);
        write_sampled(dev, sky_stage.desc_set, 6, nearest_sampler, albedo_view);
        write_sampled(dev, sky_stage.desc_set, 7, nearest_sampler, normal_view);
        write_storage_img(dev, sky_stage.desc_set, 8, hdr_internal.view);

        let taau_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::COMBINED_IMAGE_SAMPLER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::COMBINED_IMAGE_SAMPLER),
                (4, DT::STORAGE_IMAGE),
            ],
            32,
            sh.taau_spv,
            "main",
        )?;
        write_sampled(
            dev,
            taau_stage.desc_set,
            0,
            linear_sampler,
            hdr_internal.view,
        );
        write_sampled(
            dev,
            taau_stage.desc_set,
            1,
            linear_sampler,
            hdr_history.view,
        );
        write_sampled(dev, taau_stage.desc_set, 2, linear_sampler, vel_view);
        write_sampled(dev, taau_stage.desc_set, 3, nearest_sampler, depth_view);
        write_storage_img(dev, taau_stage.desc_set, 4, hdr_disp_a.view);

        let rcas_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            16,
            sh.rcas_spv,
            "main",
        )?;
        write_sampled(dev, rcas_stage.desc_set, 0, linear_sampler, hdr_disp_a.view);
        write_storage_img(dev, rcas_stage.desc_set, 1, hdr_disp_b.view);

        let mblur_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::COMBINED_IMAGE_SAMPLER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::STORAGE_IMAGE),
            ],
            32,
            sh.motion_blur_spv,
            "main",
        )?;
        write_sampled(
            dev,
            mblur_stage.desc_set,
            0,
            linear_sampler,
            hdr_disp_b.view,
        );
        write_sampled(dev, mblur_stage.desc_set, 1, linear_sampler, vel_view);
        write_storage_img(dev, mblur_stage.desc_set, 2, hdr_disp_a.view);

        let dof_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::COMBINED_IMAGE_SAMPLER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::STORAGE_IMAGE),
            ],
            32,
            sh.bokeh_dof_spv,
            "main",
        )?;
        write_sampled(dev, dof_stage.desc_set, 0, linear_sampler, hdr_disp_a.view);
        write_sampled(dev, dof_stage.desc_set, 1, nearest_sampler, depth_view);
        write_storage_img(dev, dof_stage.desc_set, 2, hdr_disp_b.view);

        let mk_bloom = |src_v, dst_v| -> Result<ComputeStage, RenderError> {
            let st = ComputeStage::create(
                dev,
                pool,
                &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
                32,
                sh.bloom_spv,
                "main",
            )?;
            write_sampled(dev, st.desc_set, 0, linear_sampler, src_v);
            write_storage_img(dev, st.desc_set, 1, dst_v);
            Ok(st)
        };
        let bloom_pre_stage = mk_bloom(hdr_disp_b.view, bloom_m0.view)?;
        let bloom_down1_stage = mk_bloom(bloom_m0.view, bloom_m1.view)?;
        let bloom_down2_stage = mk_bloom(bloom_m1.view, bloom_m2.view)?;
        let bloom_up1_stage = mk_bloom(bloom_m2.view, bloom_m1.view)?;
        let bloom_up0_stage = mk_bloom(bloom_m1.view, bloom_m0.view)?;

        let rays_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            32,
            sh.god_rays_spv,
            "main",
        )?;
        write_sampled(dev, rays_stage.desc_set, 0, nearest_sampler, depth_view);
        write_storage_img(dev, rays_stage.desc_set, 1, god_rays_img.view);

        let exp_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_BUFFER)],
            32,
            sh.auto_exposure_spv,
            "main",
        )?;
        write_sampled(dev, exp_stage.desc_set, 0, linear_sampler, hdr_disp_b.view);
        write_ssbo(dev, exp_stage.desc_set, 1, exposure_ssbo.buffer);

        let mk_tone = |lut_v| -> Result<ComputeStage, RenderError> {
            let st = ComputeStage::create(
                dev,
                pool,
                &[
                    (0, DT::COMBINED_IMAGE_SAMPLER),
                    (1, DT::COMBINED_IMAGE_SAMPLER),
                    (2, DT::COMBINED_IMAGE_SAMPLER),
                    (3, DT::COMBINED_IMAGE_SAMPLER),
                    (4, DT::STORAGE_BUFFER),
                    (5, DT::STORAGE_IMAGE),
                ],
                48,
                sh.tonemap_grade_spv,
                "main",
            )?;
            write_sampled(dev, st.desc_set, 0, linear_sampler, hdr_disp_b.view);
            write_sampled(dev, st.desc_set, 1, linear_sampler, bloom_m0.view);
            write_sampled(dev, st.desc_set, 2, linear_sampler, god_rays_img.view);
            write_sampled_with_layout(
                dev,
                st.desc_set,
                3,
                linear_sampler,
                lut_v,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            );
            write_ssbo(dev, st.desc_set, 4, exposure_ssbo.buffer);
            write_storage_img(dev, st.desc_set, 5, ldr_a.view);
            Ok(st)
        };
        let tone_neutral_stage = mk_tone(lut_neutral.view)?;
        let tone_warm_stage = mk_tone(lut_warm.view)?;

        let outline_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::COMBINED_IMAGE_SAMPLER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::STORAGE_IMAGE),
            ],
            32,
            sh.outline_spv,
            "main",
        )?;
        write_sampled(dev, outline_stage.desc_set, 0, nearest_sampler, ldr_a.view);
        write_sampled(dev, outline_stage.desc_set, 1, nearest_sampler, depth_view);
        write_sampled(dev, outline_stage.desc_set, 2, nearest_sampler, normal_view);
        write_storage_img(dev, outline_stage.desc_set, 3, ldr_b.view);

        let retro_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            32,
            sh.retro_spv,
            "main",
        )?;
        write_sampled(dev, retro_stage.desc_set, 0, nearest_sampler, ldr_b.view);
        write_storage_img(dev, retro_stage.desc_set, 1, ldr_c.view);

        Ok(Self {
            pool,
            linear_sampler,
            nearest_sampler,
            trans_lut,
            irr_lut,
            scat_lut,
            dummy_froxel,
            sky_ubo,
            exposure_ssbo,
            lut_neutral,
            lut_warm,
            hdr_internal,
            hdr_disp_a,
            hdr_disp_b,
            hdr_history,
            bloom_m0,
            bloom_m1,
            bloom_m2,
            god_rays_img,
            ldr_a,
            ldr_b,
            ldr_c,
            trans_stage,
            irr_stage,
            scat_stage,
            sky_stage,
            taau_stage,
            rcas_stage,
            mblur_stage,
            dof_stage,
            bloom_pre_stage,
            bloom_down1_stage,
            bloom_down2_stage,
            bloom_up1_stage,
            bloom_up0_stage,
            rays_stage,
            exp_stage,
            tone_neutral_stage,
            tone_warm_stage,
            outline_stage,
            retro_stage,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        for st in [
            &mut self.retro_stage,
            &mut self.outline_stage,
            &mut self.tone_warm_stage,
            &mut self.tone_neutral_stage,
            &mut self.exp_stage,
            &mut self.rays_stage,
            &mut self.bloom_up0_stage,
            &mut self.bloom_up1_stage,
            &mut self.bloom_down2_stage,
            &mut self.bloom_down1_stage,
            &mut self.bloom_pre_stage,
            &mut self.dof_stage,
            &mut self.mblur_stage,
            &mut self.rcas_stage,
            &mut self.taau_stage,
            &mut self.sky_stage,
            &mut self.scat_stage,
            &mut self.irr_stage,
            &mut self.trans_stage,
        ] {
            st.destroy(dev);
        }
        for img in [
            &mut self.ldr_c,
            &mut self.ldr_b,
            &mut self.ldr_a,
            &mut self.god_rays_img,
            &mut self.bloom_m2,
            &mut self.bloom_m1,
            &mut self.bloom_m0,
            &mut self.hdr_history,
            &mut self.hdr_disp_b,
            &mut self.hdr_disp_a,
            &mut self.hdr_internal,
            &mut self.irr_lut,
            &mut self.trans_lut,
        ] {
            img.destroy(dev);
        }
        self.lut_warm.destroy(dev);
        self.lut_neutral.destroy(dev);
        self.dummy_froxel.destroy(dev);
        self.scat_lut.destroy(dev);
        self.exposure_ssbo.destroy(dev);
        self.sky_ubo.destroy(dev);
        unsafe {
            if self.pool != vk::DescriptorPool::null() {
                dev.destroy_descriptor_pool(self.pool, None);
                self.pool = vk::DescriptorPool::null();
            }
            if self.nearest_sampler != vk::Sampler::null() {
                dev.destroy_sampler(self.nearest_sampler, None);
                self.nearest_sampler = vk::Sampler::null();
            }
            if self.linear_sampler != vk::Sampler::null() {
                dev.destroy_sampler(self.linear_sampler, None);
                self.linear_sampler = vk::Sampler::null();
            }
        }
    }
}
