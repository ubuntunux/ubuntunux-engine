//! Dynamic Cubemap IBL Probe (`blend` → `convolve` → `prefilter`) (`Phase 7-C`).

use crate::rhi::RenderError;
use crate::rhi_vk::bindless::as_pod_bytes;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::cube_image::CubeImage;
use crate::rhi_vk::pipeline::create_shader_module;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use std::ffi::CString;

struct IblPipe {
    set_layout: vk::DescriptorSetLayout,
    desc_set: vk::DescriptorSet,
    pipe_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

/// Complete GPU dynamic cubemap IBL generator (`blend` → `convolve` → `prefilter`).
pub struct DynamicCubemapIbl {
    pub sky_a: CubeImage,
    pub sky_b: CubeImage,
    pub env_blended: CubeImage,
    pub irradiance: CubeImage,
    pub prefilter: CubeImage,
    pub sampler: vk::Sampler,
    pool: vk::DescriptorPool,
    blend_pipe: IblPipe,
    convolve_pipe: IblPipe,
    prefilter_pipe: IblPipe,
}

impl DynamicCubemapIbl {
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub fn create(
        ctx: &VkContext,
        env_size: u32,
        irr_size: u32,
        pref_size: u32,
        blend_spv: &[u32],
        blend_entry: &str,
        conv_spv: &[u32],
        conv_entry: &str,
        pref_spv: &[u32],
        pref_entry: &str,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let sky_u = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
        let rw_u = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::STORAGE;
        let sky_a = CubeImage::create(ctx, env_size, sky_u)?;
        let sky_b = CubeImage::create(ctx, env_size, sky_u)?;
        sky_a.upload_procedural_sky(ctx, false)?;
        sky_b.upload_procedural_sky(ctx, true)?;

        let env_blended = CubeImage::create(ctx, env_size, rw_u)?;
        let irradiance = CubeImage::create(ctx, irr_size, rw_u)?;
        let prefilter = CubeImage::create(ctx, pref_size, rw_u)?;

        let sampler = unsafe {
            dev.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let pool = unsafe {
            dev.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(3)
                    .pool_sizes(&[
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                            descriptor_count: 4,
                        },
                        vk::DescriptorPoolSize {
                            ty: vk::DescriptorType::STORAGE_IMAGE,
                            descriptor_count: 3,
                        },
                    ]),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        use vk::DescriptorType as DT;
        let blend_pipe = build_ibl_pipe(
            dev,
            pool,
            &[
                (0, DT::COMBINED_IMAGE_SAMPLER),
                (1, DT::COMBINED_IMAGE_SAMPLER),
                (2, DT::STORAGE_IMAGE),
            ],
            blend_spv,
            blend_entry,
        )?;
        let convolve_pipe = build_ibl_pipe(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            conv_spv,
            conv_entry,
        )?;
        let prefilter_pipe = build_ibl_pipe(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            pref_spv,
            pref_entry,
        )?;

        write_cube_desc(
            dev,
            blend_pipe.desc_set,
            sampler,
            &[sky_a.cube_view, sky_b.cube_view],
            env_blended.array_view,
        );
        write_cube_desc(
            dev,
            convolve_pipe.desc_set,
            sampler,
            &[env_blended.cube_view],
            irradiance.array_view,
        );
        write_cube_desc(
            dev,
            prefilter_pipe.desc_set,
            sampler,
            &[env_blended.cube_view],
            prefilter.array_view,
        );

        Ok(Self {
            sky_a,
            sky_b,
            env_blended,
            irradiance,
            prefilter,
            sampler,
            pool,
            blend_pipe,
            convolve_pipe,
            prefilter_pipe,
        })
    }

    #[allow(unsafe_code)]
    pub fn record_update_ibl(
        &self,
        dev: &ash::Device,
        cmd: vk::CommandBuffer,
        blend_ratio: f32,
        prefilter_roughness: f32,
    ) {
        cube_barrier(
            dev,
            cmd,
            self.env_blended.image,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::GENERAL,
            vk::AccessFlags2::SHADER_WRITE,
        );
        let b_pc: [u32; 4] = [blend_ratio.clamp(0.0, 1.0).to_bits(), 0, 0, 0];
        dispatch_ibl(
            dev,
            cmd,
            &self.blend_pipe,
            as_pod_bytes(&b_pc),
            self.env_blended.size,
        );
        cube_barrier(
            dev,
            cmd,
            self.env_blended.image,
            vk::ImageLayout::GENERAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::AccessFlags2::SHADER_READ,
        );

        for img in [self.irradiance.image, self.prefilter.image] {
            cube_barrier(
                dev,
                cmd,
                img,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
                vk::AccessFlags2::SHADER_WRITE,
            );
        }
        let c_pc: [u32; 4] = [1.0_f32.to_bits(), 16, 8, 0];
        dispatch_ibl(
            dev,
            cmd,
            &self.convolve_pipe,
            as_pod_bytes(&c_pc),
            self.irradiance.size,
        );
        let p_pc: [u32; 4] = [prefilter_roughness.clamp(0.04, 1.0).to_bits(), 24, 0, 0];
        dispatch_ibl(
            dev,
            cmd,
            &self.prefilter_pipe,
            as_pod_bytes(&p_pc),
            self.prefilter.size,
        );
        for img in [self.irradiance.image, self.prefilter.image] {
            cube_barrier(
                dev,
                cmd,
                img,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags2::SHADER_READ,
            );
        }
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, dev: &ash::Device) {
        for p in [
            &mut self.blend_pipe,
            &mut self.convolve_pipe,
            &mut self.prefilter_pipe,
        ] {
            unsafe {
                if p.pipeline != vk::Pipeline::null() {
                    dev.destroy_pipeline(p.pipeline, None);
                    p.pipeline = vk::Pipeline::null();
                }
                if p.pipe_layout != vk::PipelineLayout::null() {
                    dev.destroy_pipeline_layout(p.pipe_layout, None);
                    p.pipe_layout = vk::PipelineLayout::null();
                }
                if p.set_layout != vk::DescriptorSetLayout::null() {
                    dev.destroy_descriptor_set_layout(p.set_layout, None);
                    p.set_layout = vk::DescriptorSetLayout::null();
                }
            }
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
        self.prefilter.destroy(dev);
        self.irradiance.destroy(dev);
        self.env_blended.destroy(dev);
        self.sky_b.destroy(dev);
        self.sky_a.destroy(dev);
    }
}

#[allow(unsafe_code)]
fn build_ibl_pipe(
    dev: &ash::Device,
    pool: vk::DescriptorPool,
    spec: &[(u32, vk::DescriptorType)],
    spv: &[u32],
    entry: &str,
) -> Result<IblPipe, RenderError> {
    let bindings: Vec<_> = spec
        .iter()
        .map(|&(b, ty)| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(b)
                .descriptor_type(ty)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
        })
        .collect();
    let set_layout = unsafe {
        dev.create_descriptor_set_layout(
            &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let desc_set = unsafe {
        dev.allocate_descriptor_sets(
            &vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(pool)
                .set_layouts(&[set_layout]),
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];
    let pc = [vk::PushConstantRange::default()
        .stage_flags(vk::ShaderStageFlags::COMPUTE)
        .offset(0)
        .size(16)];
    let pipe_layout = unsafe {
        dev.create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&[set_layout])
                .push_constant_ranges(&pc),
            None,
        )
    }
    .map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let module = create_shader_module(dev, spv)?;
    let entry_c = CString::new(entry).map_err(|e| RenderError::Vulkan(e.to_string()))?;
    let stage = vk::PipelineShaderStageCreateInfo::default()
        .stage(vk::ShaderStageFlags::COMPUTE)
        .module(module)
        .name(&entry_c);
    let res = unsafe {
        dev.create_compute_pipelines(
            vk::PipelineCache::null(),
            &[vk::ComputePipelineCreateInfo::default()
                .stage(stage)
                .layout(pipe_layout)],
            None,
        )
    };
    unsafe { dev.destroy_shader_module(module, None) };
    let pipeline = res.map_err(|(_, e)| RenderError::Vulkan(e.to_string()))?[0];
    Ok(IblPipe {
        set_layout,
        desc_set,
        pipe_layout,
        pipeline,
    })
}

#[allow(unsafe_code)]
fn write_cube_desc(
    dev: &ash::Device,
    set: vk::DescriptorSet,
    sampler: vk::Sampler,
    cubes: &[vk::ImageView],
    out_array: vk::ImageView,
) {
    let cube_infos: Vec<_> = cubes
        .iter()
        .map(|&v| {
            [vk::DescriptorImageInfo::default()
                .sampler(sampler)
                .image_view(v)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
        })
        .collect();
    let out_info = [vk::DescriptorImageInfo::default()
        .image_view(out_array)
        .image_layout(vk::ImageLayout::GENERAL)];
    let mut writes = Vec::with_capacity(cubes.len() + 1);
    for (i, info) in cube_infos.iter().enumerate() {
        writes.push(
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(i as u32)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(info),
        );
    }
    writes.push(
        vk::WriteDescriptorSet::default()
            .dst_set(set)
            .dst_binding(cubes.len() as u32)
            .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
            .image_info(&out_info),
    );
    unsafe { dev.update_descriptor_sets(&writes, &[]) };
}

#[allow(unsafe_code)]
fn dispatch_ibl(dev: &ash::Device, cmd: vk::CommandBuffer, p: &IblPipe, pc: &[u8], size: u32) {
    let g = size.div_ceil(8);
    unsafe {
        dev.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, p.pipeline);
        dev.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            p.pipe_layout,
            0,
            &[p.desc_set],
            &[],
        );
        dev.cmd_push_constants(cmd, p.pipe_layout, vk::ShaderStageFlags::COMPUTE, 0, pc);
        dev.cmd_dispatch(cmd, g, g, 6);
    }
}

fn cube_barrier(
    dev: &ash::Device,
    cmd: vk::CommandBuffer,
    img: vk::Image,
    old_l: vk::ImageLayout,
    new_l: vk::ImageLayout,
    dst_acc: vk::AccessFlags2,
) {
    cmd_image_barrier2_ex(
        dev,
        cmd,
        img,
        vk::ImageAspectFlags::COLOR,
        0,
        1,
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
