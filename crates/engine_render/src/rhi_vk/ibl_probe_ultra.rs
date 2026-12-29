//! Multi-Mip Split-Sum IBL Probe (`5` roughness mips + `256×256` BRDF LUT + dynamic sky probe).

use crate::rhi::RenderError;
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::cube_image::CubeImage;
use crate::rhi_vk::resources::GpuImage;
use crate::rhi_vk::ss_gi_pass::{ComputeStage, write_sampled, write_storage_img};
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;

pub(crate) const IBL_PREFILTER_MIPS: u32 = 5; // 64, 32, 16, 8, 4

pub(crate) struct UltraIblProbe {
    pub env_cube: CubeImage,
    pub irradiance: CubeImage,
    pub prefilter: CubeImage,
    pub brdf_lut: GpuImage,
    pub linear_sampler: vk::Sampler,
    pub lut_sampler: vk::Sampler,
    pool: vk::DescriptorPool,
    sky_gen_stage: ComputeStage,
    convolve_stage: ComputeStage,
    prefilter_stages: Vec<ComputeStage>,
    brdf_stage: ComputeStage,
    pub brdf_baked: bool,
}

impl UltraIblProbe {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create(
        ctx: &VkContext,
        sky_gen_spv: &[u32],
        convolve_spv: &[u32],
        prefilter_spv: &[u32],
        brdf_lut_spv: &[u32],
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let rw_u = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::STORAGE;
        let env_cube = CubeImage::create(ctx, 64, rw_u)?;
        let irradiance = CubeImage::create(ctx, 32, rw_u)?;
        let prefilter = CubeImage::create_mipmapped(ctx, 64, IBL_PREFILTER_MIPS, rw_u)?;
        let brdf_lut = GpuImage::create_2d(
            ctx,
            256,
            256,
            1,
            vk::Format::R16G16B16A16_SFLOAT,
            rw_u,
            vk::ImageAspectFlags::COLOR,
        )?;

        let linear_sampler = unsafe {
            dev.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
                    .max_lod((IBL_PREFILTER_MIPS - 1) as f32)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let lut_sampler = unsafe {
            dev.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        use vk::DescriptorType as DT;
        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(4 + IBL_PREFILTER_MIPS)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: DT::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 16,
                        },
                        vk::DescriptorPoolSize {
                            ty: DT::STORAGE_IMAGE,
                            descriptor_count: 4 + IBL_PREFILTER_MIPS,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let sky_gen_stage = ComputeStage::create(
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
            sky_gen_spv,
            "main",
        )?;
        write_storage_img(dev, sky_gen_stage.desc_set, 4, env_cube.array_view);

        let convolve_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            16,
            convolve_spv,
            "main",
        )?;
        write_sampled(
            dev,
            convolve_stage.desc_set,
            0,
            linear_sampler,
            env_cube.cube_view,
        );
        write_storage_img(dev, convolve_stage.desc_set, 1, irradiance.array_view);

        let mut prefilter_stages = Vec::with_capacity(IBL_PREFILTER_MIPS as usize);
        for m in 0..IBL_PREFILTER_MIPS as usize {
            let st = ComputeStage::create(
                dev,
                pool,
                &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
                16,
                prefilter_spv,
                "main",
            )?;
            write_sampled(dev, st.desc_set, 0, linear_sampler, env_cube.cube_view);
            write_storage_img(dev, st.desc_set, 1, prefilter.mip_array_views[m]);
            prefilter_stages.push(st);
        }

        let brdf_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::STORAGE_IMAGE)],
            0,
            brdf_lut_spv,
            "main",
        )?;
        write_storage_img(dev, brdf_stage.desc_set, 0, brdf_lut.view);

        Ok(Self {
            env_cube,
            irradiance,
            prefilter,
            brdf_lut,
            linear_sampler,
            lut_sampler,
            pool,
            sky_gen_stage,
            convolve_stage,
            prefilter_stages,
            brdf_stage,
            brdf_baked: false,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn bind_atmosphere_luts(
        &self,
        dev: &ash::Device,
        sampler: vk::Sampler,
        trans_view: vk::ImageView,
        irr_view: vk::ImageView,
        scat_view: vk::ImageView,
        ms_view: vk::ImageView,
    ) {
        write_sampled(dev, self.sky_gen_stage.desc_set, 0, sampler, trans_view);
        write_sampled(dev, self.sky_gen_stage.desc_set, 1, sampler, irr_view);
        write_sampled(dev, self.sky_gen_stage.desc_set, 2, sampler, scat_view);
        write_sampled(dev, self.sky_gen_stage.desc_set, 3, sampler, ms_view);
    }

    #[allow(unsafe_code)]
    pub(crate) fn record_bake_brdf_once(&mut self, d: &ash::Device, cmd: vk::CommandBuffer) {
        if self.brdf_baked {
            return;
        }
        let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
        cmd_image_barrier2_ex(
            d,
            cmd,
            self.brdf_lut.image,
            vk::ImageAspectFlags::COLOR,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            vk::PipelineStageFlags2::TOP_OF_PIPE,
            vk::AccessFlags2::NONE,
            comp,
            vk::AccessFlags2::SHADER_WRITE,
        );
        self.brdf_stage.dispatch(d, cmd, &[], 256, 256);
        cmd_image_barrier2_ex(
            d,
            cmd,
            self.brdf_lut.image,
            vk::ImageAspectFlags::COLOR,
            0,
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
        self.brdf_baked = true;
    }

    #[allow(unsafe_code)]
    pub(crate) fn record_update(
        &self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        sun_dir: [f32; 3],
        sun_intensity: f32,
        moon_dir: [f32; 3],
        moon_intensity: f32,
    ) {
        cube_mip_barrier(
            d,
            cmd,
            self.env_cube.image,
            1,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            vk::AccessFlags2::SHADER_WRITE,
        );
        let sky_pc = [
            sun_dir[0],
            sun_dir[1],
            sun_dir[2],
            sun_intensity,
            moon_dir[0],
            moon_dir[1],
            moon_dir[2],
            moon_intensity,
        ];
        unsafe {
            d.cmd_bind_pipeline(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.sky_gen_stage.pipeline,
            );
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.sky_gen_stage.pipe_layout,
                0,
                &[self.sky_gen_stage.desc_set],
                &[],
            );
            d.cmd_push_constants(
                cmd,
                self.sky_gen_stage.pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                as_pod_bytes(&sky_pc),
            );
            d.cmd_dispatch(cmd, 64u32.div_ceil(8), 64u32.div_ceil(8), 6);
        }
        cube_mip_barrier(
            d,
            cmd,
            self.env_cube.image,
            1,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::AccessFlags2::SHADER_READ,
        );

        cube_mip_barrier(
            d,
            cmd,
            self.irradiance.image,
            1,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            vk::AccessFlags2::SHADER_WRITE,
        );
        cube_mip_barrier(
            d,
            cmd,
            self.prefilter.image,
            IBL_PREFILTER_MIPS,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            vk::AccessFlags2::SHADER_WRITE,
        );

        let c_pc: [u32; 4] = [1.0_f32.to_bits(), 16, 8, 0];
        unsafe {
            d.cmd_bind_pipeline(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.convolve_stage.pipeline,
            );
            d.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::COMPUTE,
                self.convolve_stage.pipe_layout,
                0,
                &[self.convolve_stage.desc_set],
                &[],
            );
            d.cmd_push_constants(
                cmd,
                self.convolve_stage.pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                as_pod_bytes(&c_pc),
            );
            d.cmd_dispatch(cmd, 32u32.div_ceil(8), 32u32.div_ceil(8), 6);
        }

        for (m, st) in self.prefilter_stages.iter().enumerate() {
            let mip_sz = (64u32 >> m).max(1);
            let rough = (m as f32) / ((IBL_PREFILTER_MIPS - 1) as f32);
            let p_pc: [u32; 4] = [rough.max(0.04).to_bits(), 24, 0, 0];
            let g = mip_sz.div_ceil(8);
            unsafe {
                d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, st.pipeline);
                d.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    st.pipe_layout,
                    0,
                    &[st.desc_set],
                    &[],
                );
                d.cmd_push_constants(
                    cmd,
                    st.pipe_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    as_pod_bytes(&p_pc),
                );
                d.cmd_dispatch(cmd, g, g, 6);
            }
        }

        cube_mip_barrier(
            d,
            cmd,
            self.irradiance.image,
            1,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::AccessFlags2::SHADER_READ,
        );
        cube_mip_barrier(
            d,
            cmd,
            self.prefilter.image,
            IBL_PREFILTER_MIPS,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::AccessFlags2::SHADER_READ,
        );
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, d: &ash::Device) {
        for st in &mut self.prefilter_stages {
            st.destroy(d);
        }
        self.prefilter_stages.clear();
        self.brdf_stage.destroy(d);
        self.convolve_stage.destroy(d);
        self.sky_gen_stage.destroy(d);
        self.brdf_lut.destroy(d);
        self.prefilter.destroy(d);
        self.irradiance.destroy(d);
        self.env_cube.destroy(d);
        unsafe {
            d.destroy_sampler(self.lut_sampler, None);
            d.destroy_sampler(self.linear_sampler, None);
            d.destroy_descriptor_pool(self.pool, None);
        }
    }
}

fn cube_mip_barrier(
    d: &ash::Device,
    cmd: vk::CommandBuffer,
    img: vk::Image,
    mip_levels: u32,
    old_l: vk::ImageLayout,
    new_l: vk::ImageLayout,
    dst_acc: vk::AccessFlags2,
) {
    cmd_image_barrier2_ex(
        d,
        cmd,
        img,
        vk::ImageAspectFlags::COLOR,
        0,
        mip_levels,
        0,
        6,
        vk::QUEUE_FAMILY_IGNORED,
        vk::QUEUE_FAMILY_IGNORED,
        old_l,
        new_l,
        vk::PipelineStageFlags2::ALL_COMMANDS,
        vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
        vk::PipelineStageFlags2::COMPUTE_SHADER,
        dst_acc,
    );
}
