//! Global `Set 0` Bindless Descriptor Table + `InstanceData` / `MaterialData` / Bone Palette SSBOs
//! (`Phase 7-B`, `ADR-002` / `ADR-008`).
//!
//! Every struct matches `shaders/slang/common/bindless.slang` byte-for-byte with zero `mat3`.

use crate::procedural::build_solid_rgba_texture;
use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use ash::vk;

pub const MAX_BINDLESS_TEXTURES: u32 = 1024;

pub const SHADING_DEFAULT_LIT: f32 = 0.0;
pub const SHADING_SUBSURFACE_FACE: f32 = 1.0;
pub const SHADING_FOLIAGE: f32 = 2.0;
pub const SHADING_STYLIZED_TOON: f32 = 3.0;
pub const SHADING_UNLIT: f32 = 4.0;

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct GlobalFrameUniform {
    pub view_proj_cam_rel: [[f32; 4]; 4],
    pub prev_view_proj_cam_rel: [[f32; 4]; 4],
    pub view_cam_rel: [[f32; 4]; 4],
    pub sun_dir_intensity: [f32; 4],
    pub camera_world_pos_time: [f32; 4],
    pub jitter_curr_prev: [f32; 4],
    pub wind_dir_strength: [f32; 4],
    pub screen_size_inv: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<GlobalFrameUniform>() == 272);

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct InstanceDataGpu {
    pub camera_relative_model: [[f32; 4]; 4],
    pub prev_camera_relative_model: [[f32; 4]; 4],
    pub bounds_center_radius: [f32; 4],
    pub mesh_material_skin: [u32; 4],
    pub draw_cmd_template: [u32; 4],
}
const _: () = assert!(std::mem::size_of::<InstanceDataGpu>() == 176);

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct MaterialDataGpu {
    pub base_color_factor: [f32; 4],
    pub emissive_factor_intensity: [f32; 4],
    pub pbr_shading: [f32; 4],
    pub textures_0: [u32; 4],
    pub textures_1: [u32; 4],
    pub surface_params_0: [f32; 4],
    pub surface_params_1: [f32; 4],
    pub extra_params: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<MaterialDataGpu>() == 128);

impl Default for MaterialDataGpu {
    fn default() -> Self {
        Self {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            emissive_factor_intensity: [0.0, 0.0, 0.0, 0.0],
            pbr_shading: [0.55, 0.05, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [0, 1, 2, 0],
            textures_1: [0, 0, 0, 0],
            surface_params_0: [1.0, 0.0, 0.25, 0.0],
            surface_params_1: [0.0, 0.0, 1.0, 1.0],
            extra_params: [0.0; 4],
        }
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct GBufferPushConstants {
    pub archetype_flags: u32,
    pub frame_index: u32,
    pub dither_override: f32,
    pub pad: f32,
}
const _: () = assert!(std::mem::size_of::<GBufferPushConstants>() == 16);

/// Owns the global `Set 0` bindless descriptor table and dynamic per-frame SSBOs.
pub struct GlobalBindlessTable {
    pub set_layout: vk::DescriptorSetLayout,
    pub pool: vk::DescriptorPool,
    pub descriptor_set: vk::DescriptorSet,
    pub sampler: vk::Sampler,
    pub mip_lod_bias: f32,
    pub frame_ubo: GpuBuffer,
    pub instance_ssbo: GpuBuffer,
    pub material_ssbo: GpuBuffer,
    pub curr_bones_ssbo: GpuBuffer,
    pub prev_bones_ssbo: GpuBuffer,
    fallback_white: GpuImage,
    fallback_normal: GpuImage,
    fallback_orm: GpuImage,
    next_texture_slot: u32,
    max_instances: usize,
    max_materials: usize,
    max_bones: usize,
}

impl GlobalBindlessTable {
    #[allow(unsafe_code)]
    pub fn create(
        ctx: &VkContext,
        max_instances: usize,
        max_materials: usize,
        max_bones: usize,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let max_instances = max_instances.max(1);
        let max_materials = max_materials.max(1);
        let max_bones = max_bones.max(1);

        let all_gfx = vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT;
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1)
                .stage_flags(all_gfx),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(all_gfx),
            vk::DescriptorSetLayoutBinding::default()
                .binding(3)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX),
            vk::DescriptorSetLayoutBinding::default()
                .binding(4)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX),
            vk::DescriptorSetLayoutBinding::default()
                .binding(5)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(MAX_BINDLESS_TEXTURES)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];

        let mut binding_flags = [vk::DescriptorBindingFlags::empty(); 6];
        if ctx.bindless_supported {
            binding_flags[5] = vk::DescriptorBindingFlags::PARTIALLY_BOUND
                | vk::DescriptorBindingFlags::UPDATE_AFTER_BIND;
        }
        let mut flags_info =
            vk::DescriptorSetLayoutBindingFlagsCreateInfo::default().binding_flags(&binding_flags);
        let layout_flags = if ctx.bindless_supported {
            vk::DescriptorSetLayoutCreateFlags::UPDATE_AFTER_BIND_POOL
        } else {
            vk::DescriptorSetLayoutCreateFlags::empty()
        };
        let set_layout_info = vk::DescriptorSetLayoutCreateInfo::default()
            .flags(layout_flags)
            .bindings(&bindings)
            .push_next(&mut flags_info);
        let set_layout = unsafe { dev.create_descriptor_set_layout(&set_layout_info, None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let pool_sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: 1,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_BUFFER,
                descriptor_count: 4,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                descriptor_count: MAX_BINDLESS_TEXTURES,
            },
        ];
        let pool_flags = if ctx.bindless_supported {
            vk::DescriptorPoolCreateFlags::UPDATE_AFTER_BIND
        } else {
            vk::DescriptorPoolCreateFlags::empty()
        };
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .flags(pool_flags)
            .max_sets(1)
            .pool_sizes(&pool_sizes);
        let pool = unsafe { dev.create_descriptor_pool(&pool_info, None) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?;

        let set_layouts = [set_layout];
        let alloc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(pool)
            .set_layouts(&set_layouts);
        let descriptor_set = unsafe { dev.allocate_descriptor_sets(&alloc) }
            .map_err(|e| RenderError::Vulkan(e.to_string()))?[0];

        let sampler = create_bindless_sampler(dev, 0.0)?;
        let host_props =
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let frame_ubo = GpuBuffer::create(
            ctx,
            std::mem::size_of::<GlobalFrameUniform>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            host_props,
        )?;
        let instance_ssbo = GpuBuffer::create(
            ctx,
            (max_instances * std::mem::size_of::<InstanceDataGpu>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host_props,
        )?;
        let material_ssbo = GpuBuffer::create(
            ctx,
            (max_materials * std::mem::size_of::<MaterialDataGpu>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host_props,
        )?;
        let bone_bytes = (max_bones * std::mem::size_of::<[[f32; 4]; 4]>()) as u64;
        let curr_bones_ssbo = GpuBuffer::create(
            ctx,
            bone_bytes,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host_props,
        )?;
        let prev_bones_ssbo = GpuBuffer::create(
            ctx,
            bone_bytes,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            host_props,
        )?;

        let fallback_white =
            GpuImage::upload_texture(ctx, &build_solid_rgba_texture([255, 255, 255, 255]))?;
        let fallback_normal =
            GpuImage::upload_texture(ctx, &build_solid_rgba_texture([128, 128, 255, 255]))?;
        let fallback_orm =
            GpuImage::upload_texture(ctx, &build_solid_rgba_texture([255, 180, 12, 255]))?;

        let ubo_info = [vk::DescriptorBufferInfo::default()
            .buffer(frame_ubo.buffer)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let inst_info = [vk::DescriptorBufferInfo::default()
            .buffer(instance_ssbo.buffer)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let mat_info = [vk::DescriptorBufferInfo::default()
            .buffer(material_ssbo.buffer)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let cb_info = [vk::DescriptorBufferInfo::default()
            .buffer(curr_bones_ssbo.buffer)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let pb_info = [vk::DescriptorBufferInfo::default()
            .buffer(prev_bones_ssbo.buffer)
            .offset(0)
            .range(vk::WHOLE_SIZE)];
        let mut init_imgs = Vec::with_capacity(MAX_BINDLESS_TEXTURES as usize);
        for i in 0..MAX_BINDLESS_TEXTURES {
            let v = match i {
                1 => fallback_normal.view,
                2 => fallback_orm.view,
                _ => fallback_white.view,
            };
            init_imgs.push(
                vk::DescriptorImageInfo::default()
                    .sampler(sampler)
                    .image_view(v)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL),
            );
        }
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(descriptor_set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .buffer_info(&ubo_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptor_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&inst_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptor_set)
                .dst_binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&mat_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptor_set)
                .dst_binding(3)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&cb_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptor_set)
                .dst_binding(4)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&pb_info),
            vk::WriteDescriptorSet::default()
                .dst_set(descriptor_set)
                .dst_binding(5)
                .dst_array_element(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&init_imgs),
        ];
        unsafe { dev.update_descriptor_sets(&writes, &[]) };

        Ok(Self {
            set_layout,
            pool,
            descriptor_set,
            sampler,
            mip_lod_bias: 0.0,
            frame_ubo,
            instance_ssbo,
            material_ssbo,
            curr_bones_ssbo,
            prev_bones_ssbo,
            fallback_white,
            fallback_normal,
            fallback_orm,
            next_texture_slot: 3, // 0=white, 1=flat normal, 2=default ORM
            max_instances,
            max_materials,
            max_bones,
        })
    }

    #[allow(unsafe_code)]
    pub fn register_texture(
        &mut self,
        ctx: &VkContext,
        view: vk::ImageView,
    ) -> Result<u32, RenderError> {
        if self.next_texture_slot >= MAX_BINDLESS_TEXTURES {
            return Err(RenderError::Vulkan(
                "bindless texture table exhausted".to_owned(),
            ));
        }
        let slot = self.next_texture_slot;
        self.next_texture_slot += 1;
        let info = [vk::DescriptorImageInfo::default()
            .sampler(self.sampler)
            .image_view(view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let write = [vk::WriteDescriptorSet::default()
            .dst_set(self.descriptor_set)
            .dst_binding(5)
            .dst_array_element(slot)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .image_info(&info)];
        unsafe { ctx.device.update_descriptor_sets(&write, &[]) };
        Ok(slot)
    }

    /// Overwrites an existing bindless texture array slot in place (for live hot-reload).
    #[allow(unsafe_code)]
    pub fn update_texture_slot(&self, ctx: &VkContext, slot: u32, view: vk::ImageView) {
        if slot >= MAX_BINDLESS_TEXTURES {
            return;
        }
        let info = [vk::DescriptorImageInfo::default()
            .sampler(self.sampler)
            .image_view(view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let write = [vk::WriteDescriptorSet::default()
            .dst_set(self.descriptor_set)
            .dst_binding(5)
            .dst_array_element(slot)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .image_info(&info)];
        unsafe { ctx.device.update_descriptor_sets(&write, &[]) };
    }

    pub fn upload_frame_data(
        &self,
        ctx: &VkContext,
        frame: &GlobalFrameUniform,
        instances: &[InstanceDataGpu],
        materials: &[MaterialDataGpu],
        curr_bones: &[[[f32; 4]; 4]],
        prev_bones: &[[[f32; 4]; 4]],
    ) -> Result<(), RenderError> {
        if instances.len() > self.max_instances {
            return Err(RenderError::Vulkan(
                "instance SSBO capacity exceeded".to_owned(),
            ));
        }
        if materials.len() > self.max_materials {
            return Err(RenderError::Vulkan(
                "material SSBO capacity exceeded".to_owned(),
            ));
        }
        if curr_bones.len() > self.max_bones || prev_bones.len() > self.max_bones {
            return Err(RenderError::Vulkan(
                "bone palette SSBO capacity exceeded".to_owned(),
            ));
        }
        self.frame_ubo
            .write_bytes(&ctx.device, as_pod_bytes(std::slice::from_ref(frame)))?;
        if !instances.is_empty() {
            self.instance_ssbo
                .write_bytes(&ctx.device, as_pod_bytes(instances))?;
        }
        if !materials.is_empty() {
            self.material_ssbo
                .write_bytes(&ctx.device, as_pod_bytes(materials))?;
        }
        if !curr_bones.is_empty() {
            self.curr_bones_ssbo
                .write_bytes(&ctx.device, as_pod_bytes(curr_bones))?;
        }
        if !prev_bones.is_empty() {
            self.prev_bones_ssbo
                .write_bytes(&ctx.device, as_pod_bytes(prev_bones))?;
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, device: &ash::Device) {
        self.fallback_white.destroy(device);
        self.fallback_normal.destroy(device);
        self.fallback_orm.destroy(device);
        self.frame_ubo.destroy(device);
        self.instance_ssbo.destroy(device);
        self.material_ssbo.destroy(device);
        self.curr_bones_ssbo.destroy(device);
        self.prev_bones_ssbo.destroy(device);
        unsafe {
            if self.sampler != vk::Sampler::null() {
                device.destroy_sampler(self.sampler, None);
                self.sampler = vk::Sampler::null();
            }
            if self.pool != vk::DescriptorPool::null() {
                device.destroy_descriptor_pool(self.pool, None);
                self.pool = vk::DescriptorPool::null();
            }
            if self.set_layout != vk::DescriptorSetLayout::null() {
                device.destroy_descriptor_set_layout(self.set_layout, None);
                self.set_layout = vk::DescriptorSetLayout::null();
            }
        }
    }
}

#[allow(unsafe_code)]
fn create_bindless_sampler(
    device: &ash::Device,
    mip_bias: f32,
) -> Result<vk::Sampler, RenderError> {
    let info = vk::SamplerCreateInfo::default()
        .mag_filter(vk::Filter::LINEAR)
        .min_filter(vk::Filter::LINEAR)
        .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
        .address_mode_u(vk::SamplerAddressMode::REPEAT)
        .address_mode_v(vk::SamplerAddressMode::REPEAT)
        .address_mode_w(vk::SamplerAddressMode::REPEAT)
        .mip_lod_bias(mip_bias)
        .min_lod(0.0)
        .max_lod(vk::LOD_CLAMP_NONE);
    unsafe { device.create_sampler(&info, None) }.map_err(|e| RenderError::Vulkan(e.to_string()))
}

#[allow(unsafe_code)]
pub(crate) fn as_pod_bytes<T: Copy>(slice: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr() as *const u8, std::mem::size_of_val(slice)) }
}
