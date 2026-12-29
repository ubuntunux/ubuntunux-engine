//! True 2D Stockham IFFT Ocean (`N = 256`) + Forward Water/Refractive Surface GPU pass.

use crate::rhi::{RenderError, ShaderBinaryPair};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::ocean_water_pipe::build_water_pipe;
use crate::rhi_vk::resources::GpuImage;
use crate::rhi_vk::ss_gi_pass::{
    ComputeStage, write_sampled, write_sampled_with_layout, write_storage_img,
};
use ash::vk;

pub(crate) const OCEAN_FFT_SIZE: u32 = 256;
pub(crate) const OCEAN_PATCH_SIZE_M: f32 = 128.0;

pub(crate) struct OceanIfftPass {
    pool: vk::DescriptorPool,
    sampler: vk::Sampler,
    pub(crate) h0_img: GpuImage,
    pub(crate) spec_imgs: [GpuImage; 3],
    pub(crate) tmp_img: GpuImage,
    pub(crate) out_imgs: [GpuImage; 3],
    pub disp_foam: GpuImage,
    pub normal_var: GpuImage,
    pub opaque_copy: GpuImage,
    pub(crate) h0_stage: ComputeStage,
    pub(crate) time_stage: ComputeStage,
    pub(crate) ifft_x_stages: [ComputeStage; 3],
    pub(crate) ifft_y_stages: [ComputeStage; 3],
    pub(crate) assemble_stage: ComputeStage,
    water_set_layout: vk::DescriptorSetLayout,
    pub(crate) water_set: vk::DescriptorSet,
    pub(crate) water_pipe_layout: vk::PipelineLayout,
    pub(crate) water_pipe: vk::Pipeline,
    pub(crate) last_wind_key: Option<(u32, u32, u32)>,
}

impl OceanIfftPass {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn create(
        ctx: &VkContext,
        int_w: u32,
        int_h: u32,
        bindless_layout: vk::DescriptorSetLayout,
        depth_view: vk::ImageView,
        ibl_sampler: vk::Sampler,
        ibl_cube_view: vk::ImageView,
        h0_spv: &[u32],
        time_spv: &[u32],
        ifft_spv: &[u32],
        assemble_spv: &[u32],
        water_sh: &ShaderBinaryPair,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let fmt = vk::Format::R16G16B16A16_SFLOAT;
        let rw_u = vk::ImageUsageFlags::STORAGE
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        let asp = vk::ImageAspectFlags::COLOR;

        let h0_img = GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?;
        let spec_imgs = [
            GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?,
            GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?,
            GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?,
        ];
        let tmp_img = GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?;
        let out_imgs = [
            GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?,
            GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?,
            GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?,
        ];
        let disp_foam =
            GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?;
        let normal_var =
            GpuImage::create_2d(ctx, OCEAN_FFT_SIZE, OCEAN_FFT_SIZE, 1, fmt, rw_u, asp)?;
        let opaque_copy = GpuImage::create_2d(ctx, int_w, int_h, 1, fmt, rw_u, asp)?;

        let sampler = unsafe {
            dev.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::REPEAT)
                    .address_mode_v(vk::SamplerAddressMode::REPEAT),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        use vk::DescriptorType as DT;
        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(12)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: DT::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 24,
                        },
                        vk::DescriptorPoolSize {
                            ty: DT::STORAGE_IMAGE,
                            descriptor_count: 16,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let h0_stage =
            ComputeStage::create(dev, pool, &[(0, DT::STORAGE_IMAGE)], 32, h0_spv, "main")?;
        write_storage_img(dev, h0_stage.desc_set, 0, h0_img.view);

        let time_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::COMBINED_IMAGE_SAMPLER),
                (1, DT::STORAGE_IMAGE),
                (2, DT::STORAGE_IMAGE),
                (3, DT::STORAGE_IMAGE),
            ],
            16,
            time_spv,
            "main",
        )?;
        write_sampled(dev, time_stage.desc_set, 0, sampler, h0_img.view);
        for (i, img) in spec_imgs.iter().enumerate() {
            write_storage_img(dev, time_stage.desc_set, (i + 1) as u32, img.view);
        }

        let make_ifft =
            |src: vk::ImageView, dst: vk::ImageView| -> Result<ComputeStage, RenderError> {
                let st = ComputeStage::create(
                    dev,
                    pool,
                    &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
                    16,
                    ifft_spv,
                    "main",
                )?;
                write_sampled(dev, st.desc_set, 0, sampler, src);
                write_storage_img(dev, st.desc_set, 1, dst);
                Ok(st)
            };
        let ifft_x_stages = [
            make_ifft(spec_imgs[0].view, tmp_img.view)?,
            make_ifft(spec_imgs[1].view, tmp_img.view)?,
            make_ifft(spec_imgs[2].view, tmp_img.view)?,
        ];
        let ifft_y_stages = [
            make_ifft(tmp_img.view, out_imgs[0].view)?,
            make_ifft(tmp_img.view, out_imgs[1].view)?,
            make_ifft(tmp_img.view, out_imgs[2].view)?,
        ];

        let assemble_stage = ComputeStage::create(
            dev,
            pool,
            &[
                (0, DT::COMBINED_IMAGE_SAMPLER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::COMBINED_IMAGE_SAMPLER),
                (3, DT::STORAGE_IMAGE),
                (4, DT::STORAGE_IMAGE),
            ],
            16,
            assemble_spv,
            "main",
        )?;
        for (i, img) in out_imgs.iter().enumerate() {
            write_sampled(dev, assemble_stage.desc_set, i as u32, sampler, img.view);
        }
        write_storage_img(dev, assemble_stage.desc_set, 3, disp_foam.view);
        write_storage_img(dev, assemble_stage.desc_set, 4, normal_var.view);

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
            vk::DescriptorSetLayoutBinding::default()
                .binding(3)
                .descriptor_type(DT::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(4)
                .descriptor_type(DT::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let water_set_layout = unsafe {
            dev.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&w_bindings),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let water_set = unsafe {
            dev.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&[water_set_layout]),
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];
        write_sampled(dev, water_set, 0, sampler, disp_foam.view);
        write_sampled(dev, water_set, 1, sampler, opaque_copy.view);
        write_sampled_with_layout(
            dev,
            water_set,
            2,
            sampler,
            depth_view,
            vk::ImageLayout::DEPTH_READ_ONLY_OPTIMAL,
        );
        write_sampled(dev, water_set, 3, sampler, normal_var.view);
        write_sampled(dev, water_set, 4, ibl_sampler, ibl_cube_view);

        let (water_pipe_layout, water_pipe) =
            build_water_pipe(dev, bindless_layout, water_set_layout, water_sh)?;

        Ok(Self {
            pool,
            sampler,
            h0_img,
            spec_imgs,
            tmp_img,
            out_imgs,
            disp_foam,
            normal_var,
            opaque_copy,
            h0_stage,
            time_stage,
            ifft_x_stages,
            ifft_y_stages,
            assemble_stage,
            water_set_layout,
            water_set,
            water_pipe_layout,
            water_pipe,
            last_wind_key: None,
        })
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, d: &ash::Device) {
        self.assemble_stage.destroy(d);
        for st in &mut self.ifft_y_stages {
            st.destroy(d);
        }
        for st in &mut self.ifft_x_stages {
            st.destroy(d);
        }
        self.time_stage.destroy(d);
        self.h0_stage.destroy(d);
        self.opaque_copy.destroy(d);
        self.normal_var.destroy(d);
        self.disp_foam.destroy(d);
        for img in &mut self.out_imgs {
            img.destroy(d);
        }
        self.tmp_img.destroy(d);
        for img in &mut self.spec_imgs {
            img.destroy(d);
        }
        self.h0_img.destroy(d);
        unsafe {
            d.destroy_pipeline(self.water_pipe, None);
            d.destroy_pipeline_layout(self.water_pipe_layout, None);
            d.destroy_descriptor_set_layout(self.water_set_layout, None);
            d.destroy_sampler(self.sampler, None);
            d.destroy_descriptor_pool(self.pool, None);
        }
    }
}
