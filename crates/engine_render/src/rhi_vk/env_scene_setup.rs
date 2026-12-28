//! Pipelines, buffers, 2D/3D LUTs, and descriptor wiring for `EnvironmentScenePass` (`Phase 7-D`).

use crate::rhi::{RenderError, ShaderBinaryPair};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::ss_gi_pass::{
    ComputeStage, write_sampled, write_sampled_with_layout, write_ssbo, write_storage_img,
    write_ubo,
};
use crate::rhi_vk::volume_image::GpuImage3D;
use ash::vk;

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct SkyCompositeUniform {
    pub inv_view_proj_cam_rel: [[f32; 4]; 4],
    pub sun_dir_intensity: [f32; 4],
    pub moon_dir_intensity: [f32; 4],
    pub sky_params: [f32; 4],
    pub screen_size_inv: [f32; 4],
    pub camera_params: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<SkyCompositeUniform>() == 144);

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct FogLightGpu {
    pub position_radius: [f32; 4],
    pub color_intensity: [f32; 4],
}

pub struct Phase7dShaderBlobs<'a> {
    pub gbuffer_standard: &'a ShaderBinaryPair,
    pub atmo_transmittance_spv: &'a [u32],
    pub atmo_irradiance_spv: &'a [u32],
    pub atmo_scattering_spv: &'a [u32],
    pub atmo_sky_composite_spv: &'a [u32],
    pub froxel_inject_spv: &'a [u32],
    pub froxel_integrate_spv: &'a [u32],
    pub fft_ocean_spectrum_spv: &'a [u32],
    pub water_shaders: &'a ShaderBinaryPair,
    pub fx_shaders: &'a ShaderBinaryPair,
}

pub(crate) struct EnvGpuResources {
    pub pool: vk::DescriptorPool,
    pub linear_sampler: vk::Sampler,
    pub nearest_sampler: vk::Sampler,
    pub transmittance_lut: GpuImage,
    pub irradiance_lut: GpuImage,
    pub scattering_lut: GpuImage3D,
    pub froxel_raw: GpuImage3D,
    pub froxel_integrated: GpuImage3D,
    pub ocean_disp: GpuImage,
    pub hdr_main: GpuImage,
    pub hdr_opaque_copy: GpuImage,
    pub sky_ubo: GpuBuffer,
    pub fog_lights_ssbo: GpuBuffer,
    pub trans_stage: ComputeStage,
    pub irr_stage: ComputeStage,
    pub scat_stage: ComputeStage,
    pub frox_inj_stage: ComputeStage,
    pub frox_int_stage: ComputeStage,
    pub ocean_stage: ComputeStage,
    pub sky_comp_stage: ComputeStage,
    pub water_set1_layout: vk::DescriptorSetLayout,
    pub water_set1: vk::DescriptorSet,
    pub water_pipe: ForwardTranslucentPipe,
    pub fx_pipe: ForwardTranslucentPipe,
}

use crate::rhi_vk::translucent_pipe::ForwardTranslucentPipe;

impl EnvGpuResources {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create(
        ctx: &VkContext,
        width: u32,
        height: u32,
        bindless_set_layout: vk::DescriptorSetLayout,
        depth_view: vk::ImageView,
        albedo_view: vk::ImageView,
        normal_view: vk::ImageView,
        sh: &Phase7dShaderBlobs<'_>,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let linear_sampler = make_sampler(
            dev,
            vk::Filter::LINEAR,
            vk::SamplerAddressMode::CLAMP_TO_EDGE,
        )?;
        let nearest_sampler = make_sampler(
            dev,
            vk::Filter::NEAREST,
            vk::SamplerAddressMode::CLAMP_TO_EDGE,
        )?;

        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(8)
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
                            descriptor_count: 16,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_IMAGE,
                            descriptor_count: 8,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let u_lut = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC;
        let u_hdr = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        let f16 = vk::Format::R16G16B16A16_SFLOAT;
        let asp = vk::ImageAspectFlags::COLOR;

        let transmittance_lut = GpuImage::create_2d(ctx, 256, 64, 1, f16, u_lut, asp)?;
        let irradiance_lut = GpuImage::create_2d(ctx, 64, 16, 1, f16, u_lut, asp)?;
        let scattering_lut = GpuImage3D::create(ctx, 32, 32, 32, u_lut)?;
        let froxel_raw = GpuImage3D::create(ctx, 80, 45, 32, u_lut)?;
        let froxel_integrated = GpuImage3D::create(ctx, 80, 45, 32, u_lut)?;
        let ocean_disp = GpuImage::create_2d(ctx, 128, 128, 1, f16, u_lut, asp)?;
        let hdr_main = GpuImage::create_2d(ctx, width, height, 1, f16, u_hdr, asp)?;
        let hdr_opaque_copy = GpuImage::create_2d(ctx, width, height, 1, f16, u_hdr, asp)?;

        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let sky_ubo = GpuBuffer::create(
            ctx,
            std::mem::size_of::<SkyCompositeUniform>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            host,
        )?;
        let fog_lights_ssbo = GpuBuffer::create(
            ctx,
            (16 * std::mem::size_of::<FogLightGpu>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host,
        )?;

        use vk::DescriptorType as DT;
        let trans_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::STORAGE_IMAGE)],
            48,
            sh.atmo_transmittance_spv,
            "main",
        )?;
        write_storage_img(dev, trans_stage.desc_set, 0, transmittance_lut.view);

        let irr_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            32,
            sh.atmo_irradiance_spv,
            "main",
        )?;
        write_sampled(
            dev,
            irr_stage.desc_set,
            0,
            linear_sampler,
            transmittance_lut.view,
        );
        write_storage_img(dev, irr_stage.desc_set, 1, irradiance_lut.view);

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
        write_sampled(
            dev,
            scat_stage.desc_set,
            0,
            linear_sampler,
            transmittance_lut.view,
        );
        write_sampled(
            dev,
            scat_stage.desc_set,
            1,
            linear_sampler,
            irradiance_lut.view,
        );
        write_storage_img(dev, scat_stage.desc_set, 2, scattering_lut.view);

        let frox_inj_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::STORAGE_BUFFER), (1, DT::STORAGE_IMAGE)],
            64,
            sh.froxel_inject_spv,
            "main",
        )?;
        write_ssbo(dev, frox_inj_stage.desc_set, 0, fog_lights_ssbo.buffer);
        write_storage_img(dev, frox_inj_stage.desc_set, 1, froxel_raw.view);

        let frox_int_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            16,
            sh.froxel_integrate_spv,
            "main",
        )?;
        write_sampled(
            dev,
            frox_int_stage.desc_set,
            0,
            linear_sampler,
            froxel_raw.view,
        );
        write_storage_img(dev, frox_int_stage.desc_set, 1, froxel_integrated.view);

        let ocean_stage = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::STORAGE_IMAGE)],
            32,
            sh.fft_ocean_spectrum_spv,
            "main",
        )?;
        write_storage_img(dev, ocean_stage.desc_set, 0, ocean_disp.view);

        let sky_comp_stage = ComputeStage::create(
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
        write_ubo(dev, sky_comp_stage.desc_set, 0, sky_ubo.buffer);
        write_sampled(
            dev,
            sky_comp_stage.desc_set,
            1,
            linear_sampler,
            transmittance_lut.view,
        );
        write_sampled(
            dev,
            sky_comp_stage.desc_set,
            2,
            linear_sampler,
            irradiance_lut.view,
        );
        write_sampled(
            dev,
            sky_comp_stage.desc_set,
            3,
            linear_sampler,
            scattering_lut.view,
        );
        write_sampled(
            dev,
            sky_comp_stage.desc_set,
            4,
            linear_sampler,
            froxel_integrated.view,
        );
        write_sampled(dev, sky_comp_stage.desc_set, 5, nearest_sampler, depth_view);
        write_sampled(
            dev,
            sky_comp_stage.desc_set,
            6,
            nearest_sampler,
            albedo_view,
        );
        write_sampled(
            dev,
            sky_comp_stage.desc_set,
            7,
            nearest_sampler,
            normal_view,
        );
        write_storage_img(dev, sky_comp_stage.desc_set, 8, hdr_main.view);

        // Set 1 for water_surface.slang
        let w_bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(DT::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(DT::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(DT::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let water_set1_layout = unsafe {
            dev.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&w_bindings),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let water_set1 = unsafe {
            dev.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&[water_set1_layout]),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];
        write_sampled(dev, water_set1, 0, linear_sampler, ocean_disp.view);
        write_sampled(dev, water_set1, 1, linear_sampler, hdr_opaque_copy.view);
        write_sampled_with_layout(
            dev,
            water_set1,
            2,
            nearest_sampler,
            depth_view,
            vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL,
        );

        let water_pipe = ForwardTranslucentPipe::create(
            dev,
            &[bindless_set_layout, water_set1_layout],
            sh.water_shaders,
            false,
        )?;
        let fx_pipe =
            ForwardTranslucentPipe::create(dev, &[bindless_set_layout], sh.fx_shaders, true)?;

        Ok(Self {
            pool,
            linear_sampler,
            nearest_sampler,
            transmittance_lut,
            irradiance_lut,
            scattering_lut,
            froxel_raw,
            froxel_integrated,
            ocean_disp,
            hdr_main,
            hdr_opaque_copy,
            sky_ubo,
            fog_lights_ssbo,
            trans_stage,
            irr_stage,
            scat_stage,
            frox_inj_stage,
            frox_int_stage,
            ocean_stage,
            sky_comp_stage,
            water_set1_layout,
            water_set1,
            water_pipe,
            fx_pipe,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        self.fx_pipe.destroy(dev);
        self.water_pipe.destroy(dev);
        unsafe {
            if self.water_set1_layout != vk::DescriptorSetLayout::null() {
                dev.destroy_descriptor_set_layout(self.water_set1_layout, None);
                self.water_set1_layout = vk::DescriptorSetLayout::null();
            }
        }
        for st in [
            &mut self.sky_comp_stage,
            &mut self.ocean_stage,
            &mut self.frox_int_stage,
            &mut self.frox_inj_stage,
            &mut self.scat_stage,
            &mut self.irr_stage,
            &mut self.trans_stage,
        ] {
            st.destroy(dev);
        }
        self.fog_lights_ssbo.destroy(dev);
        self.sky_ubo.destroy(dev);
        self.hdr_opaque_copy.destroy(dev);
        self.hdr_main.destroy(dev);
        self.ocean_disp.destroy(dev);
        self.froxel_integrated.destroy(dev);
        self.froxel_raw.destroy(dev);
        self.scattering_lut.destroy(dev);
        self.irradiance_lut.destroy(dev);
        self.transmittance_lut.destroy(dev);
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

#[allow(unsafe_code)]
fn make_sampler(
    dev: &ash::Device,
    filter: vk::Filter,
    mode: vk::SamplerAddressMode,
) -> Result<vk::Sampler, RenderError> {
    unsafe {
        dev.create_sampler(
            &vk::SamplerCreateInfo::default()
                .mag_filter(filter)
                .min_filter(filter)
                .address_mode_u(mode)
                .address_mode_v(mode)
                .address_mode_w(mode),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))
}
