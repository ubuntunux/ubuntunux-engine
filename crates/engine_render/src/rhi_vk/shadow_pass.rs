//! 4-Cascade Texel-Snapped CSM + 8-Light Dual-Paraboloid Point Shadow (`DPSM`) GPU pass.
//! Standard `[0..1]` depth convention (`CompareOp::LESS_OR_EQUAL`, clear `1.0`).

use crate::passes::LightDataGpu;
use crate::rhi::{RenderError, ShaderBinaryPair};
use crate::rhi_vk::arena::GeometryArena;
use crate::rhi_vk::bindless::{GlobalBindlessTable, as_pod_bytes};
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::full_gfx_config::SurfaceArchetype;
use crate::rhi_vk::full_gfx_types::mat4_to_cols;
use crate::rhi_vk::resources::GpuBuffer;
use crate::rhi_vk::shadow_pass_pipe::{DepthArrayImage, build_depth_pipe, clear_depth_att};
use crate::rhi_vk::skinned_arena::SkinnedGeometryArena;
use crate::rhi_vk::transfer::cmd_image_barrier2_ex;
use ash::vk;
use core_math::Vec3;
use nalgebra::{Matrix4, Point3, Vector3};

pub(crate) const CSM_RES: u32 = 2048;
pub(crate) const CSM_LAYERS: u32 = 4;
pub(crate) const DPSM_TILE: u32 = crate::rhi_vk::stoneage_ultra_constants::DPSM_TILE_ULTRA;
pub(crate) const DPSM_ACTIVE_LIGHTS: usize =
    crate::rhi_vk::stoneage_ultra_constants::DPSM_LIGHT_COUNT_ULTRA;
pub(crate) const DPSM_MAX_LIGHTS: usize = 8;
pub(crate) const DPSM_W: u32 = DPSM_TILE * (DPSM_ACTIVE_LIGHTS as u32); // 2048
pub(crate) const DPSM_H: u32 = DPSM_TILE * 2; // 1024

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct ShadowDepthPc {
    pub light_vp: [[f32; 4]; 4],
    pub dpsm_pos_inv_rad: [f32; 4],
    pub flags: [f32; 4], // hemi_sign, alpha_test, wind_flag, pad
}
const _: () = assert!(std::mem::size_of::<ShadowDepthPc>() == 96);

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub(crate) struct ShadowUniformGpu {
    pub csm_vp: [[[f32; 4]; 4]; 4],
    pub csm_splits: [f32; 4],
    pub csm_texel_sizes: [f32; 4],
    pub dpsm_lights: [[f32; 4]; DPSM_MAX_LIGHTS],
    pub shadow_flags: [u32; 4], // csm_count, enable_pcss, dpsm_count, enable_contact
}
const _: () = assert!(std::mem::size_of::<ShadowUniformGpu>() == 432);

pub(crate) struct ShadowAtlasPass {
    csm: DepthArrayImage,
    dpsm: DepthArrayImage,
    pub sampler: vk::Sampler,
    pub shadow_ubo: GpuBuffer,
    static_layout: vk::PipelineLayout,
    static_pipe: vk::Pipeline,
    static_nocull_pipe: vk::Pipeline,
    skinned_layout: vk::PipelineLayout,
    skinned_pipe: vk::Pipeline,
}

impl ShadowAtlasPass {
    #[allow(unsafe_code)]
    pub(crate) fn create(
        ctx: &VkContext,
        bindless_layout: vk::DescriptorSetLayout,
        static_sh: &ShaderBinaryPair,
        skinned_sh: &ShaderBinaryPair,
    ) -> Result<Self, RenderError> {
        let dev = &ctx.device;
        let csm = DepthArrayImage::create(
            ctx,
            CSM_RES,
            CSM_RES,
            CSM_LAYERS,
            vk::ImageViewType::TYPE_2D_ARRAY,
        )?;
        let dpsm = DepthArrayImage::create(ctx, DPSM_W, DPSM_H, 1, vk::ImageViewType::TYPE_2D)?;
        let sampler = unsafe {
            dev.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::NEAREST)
                    .min_filter(vk::Filter::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )
        }
        .map_err(|e| RenderError::Vulkan(e.to_string()))?;
        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let shadow_ubo = GpuBuffer::create(
            ctx,
            std::mem::size_of::<ShadowUniformGpu>() as u64,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            host,
        )?;

        let (static_layout, static_pipe) = build_depth_pipe(
            dev,
            bindless_layout,
            static_sh,
            false,
            vk::CullModeFlags::BACK,
        )?;
        let (sl2, static_nocull_pipe) = build_depth_pipe(
            dev,
            bindless_layout,
            static_sh,
            false,
            vk::CullModeFlags::NONE,
        )?;
        unsafe { dev.destroy_pipeline_layout(sl2, None) };
        let (skinned_layout, skinned_pipe) = build_depth_pipe(
            dev,
            bindless_layout,
            skinned_sh,
            true,
            vk::CullModeFlags::BACK,
        )?;

        Ok(Self {
            csm,
            dpsm,
            sampler,
            shadow_ubo,
            static_layout,
            static_pipe,
            static_nocull_pipe,
            skinned_layout,
            skinned_pipe,
        })
    }

    pub(crate) fn csm_view(&self) -> vk::ImageView {
        self.csm.sampled_view
    }

    pub(crate) fn dpsm_view(&self) -> vk::ImageView {
        self.dpsm.sampled_view
    }

    /// Computes texel-snapped camera-relative 4-cascade ortho VPs (LH, depth `[0..1]`).
    pub(crate) fn build_shadow_uniform(
        sun_dir: Vec3,
        lights: &[LightDataGpu],
        csm_count: u32,
        enable_pcss: bool,
        enable_dpsm: bool,
        enable_contact: bool,
    ) -> ShadowUniformGpu {
        let splits = crate::rhi_vk::stoneage_ultra_constants::CSM_SPLITS_ULTRA;
        let mut csm_vp = [[[0.0_f32; 4]; 4]; 4];
        let mut texel_sizes = [0.05_f32; 4];
        let light_dir = Vector3::new(sun_dir.x, sun_dir.y, sun_dir.z).normalize();
        let up_ref = if light_dir.y.abs() > 0.92 {
            Vector3::z()
        } else {
            Vector3::y()
        };
        let eye =
            Point3::from(light_dir * crate::rhi_vk::stoneage_ultra_constants::CSM_EYE_OFFSET_M);
        let lv = Matrix4::look_at_lh(&eye, &Point3::origin(), &up_ref);

        for i in 0..4 {
            let r = splits[i];
            let texel_world = (r * 2.0) / (CSM_RES as f32);
            texel_sizes[i] = texel_world;
            // Texel-snap ortho origin in light view space to eliminate shimmering.
            let snap_x = (lv.m14 / texel_world).round() * texel_world;
            let snap_y = (lv.m24 / texel_world).round() * texel_world;
            let mut snapped_lv = lv;
            snapped_lv.m14 = snap_x;
            snapped_lv.m24 = snap_y;
            let proj = ortho_lh_zo(
                -r,
                r,
                -r,
                r,
                1.0,
                crate::rhi_vk::stoneage_ultra_constants::CSM_SHADOW_DEPTH_M,
            );
            csm_vp[i] = mat4_to_cols(&(proj * snapped_lv));
        }

        let dpsm_count = if enable_dpsm {
            lights.len().min(DPSM_ACTIVE_LIGHTS)
        } else {
            0
        };
        let mut dpsm_lights = [[0.0_f32; 4]; DPSM_MAX_LIGHTS];
        for (i, slot) in dpsm_lights.iter_mut().enumerate().take(dpsm_count) {
            *slot = lights[i].position_radius;
        }
        ShadowUniformGpu {
            csm_vp,
            csm_splits: splits,
            csm_texel_sizes: texel_sizes,
            dpsm_lights,
            shadow_flags: [
                csm_count.min(CSM_LAYERS),
                u32::from(enable_pcss),
                dpsm_count as u32,
                u32::from(enable_contact),
            ],
        }
    }

    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub(crate) fn record_shadows_with_cmds(
        &self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        bindless: &GlobalBindlessTable,
        static_arena: &GeometryArena,
        skinned_arena: &SkinnedGeometryArena,
        shadow_indirect_buf: vk::Buffer,
        buckets: &[(u32, u32); SurfaceArchetype::GBUFFER_COUNT],
        u: &ShadowUniformGpu,
    ) {
        let depth_stage = vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS
            | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS;
        cmd_image_barrier2_ex(
            d,
            cmd,
            self.csm.image,
            vk::ImageAspectFlags::DEPTH,
            0,
            1,
            0,
            CSM_LAYERS,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
            vk::PipelineStageFlags2::TOP_OF_PIPE,
            vk::AccessFlags2::NONE,
            depth_stage,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
        );
        cmd_image_barrier2_ex(
            d,
            cmd,
            self.dpsm.image,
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
            depth_stage,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
        );

        let stride = std::mem::size_of::<vk::DrawIndexedIndirectCommand>() as u64;
        let csm_cnt = u.shadow_flags[0].min(CSM_LAYERS);
        for c in 0..CSM_LAYERS as usize {
            let ext = vk::Extent2D {
                width: CSM_RES,
                height: CSM_RES,
            };
            let d_att = clear_depth_att(self.csm.layer_views[c]);
            let ri = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D::default(),
                    extent: ext,
                })
                .layer_count(1)
                .depth_attachment(&d_att);
            unsafe {
                d.cmd_begin_rendering(cmd, &ri);
                if (c as u32) < csm_cnt {
                    d.cmd_set_viewport(
                        cmd,
                        0,
                        &[vk::Viewport {
                            x: 0.0,
                            y: 0.0,
                            width: CSM_RES as f32,
                            height: CSM_RES as f32,
                            min_depth: 0.0,
                            max_depth: 1.0,
                        }],
                    );
                    d.cmd_set_scissor(
                        cmd,
                        0,
                        &[vk::Rect2D {
                            offset: vk::Offset2D::default(),
                            extent: ext,
                        }],
                    );
                    self.emit_bucket_draws(
                        d,
                        cmd,
                        bindless,
                        static_arena,
                        skinned_arena,
                        shadow_indirect_buf,
                        stride,
                        buckets,
                        u.csm_vp[c],
                        [0.0; 4],
                        1.0,
                    );
                }
                d.cmd_end_rendering(cmd);
            }
        }

        let dpsm_cnt = u.shadow_flags[2].min(DPSM_ACTIVE_LIGHTS as u32) as usize;
        let d_att = clear_depth_att(self.dpsm.layer_views[0]);
        let ri = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent: vk::Extent2D {
                    width: DPSM_W,
                    height: DPSM_H,
                },
            })
            .layer_count(1)
            .depth_attachment(&d_att);
        unsafe {
            d.cmd_begin_rendering(cmd, &ri);
            for li in 0..dpsm_cnt {
                let lp = u.dpsm_lights[li];
                let rad = lp[3].max(0.25);
                for (hemi, sign) in [(0u32, 1.0_f32), (1u32, -1.0_f32)] {
                    let ox = (li as u32) * DPSM_TILE;
                    let oy = hemi * DPSM_TILE;
                    d.cmd_set_viewport(
                        cmd,
                        0,
                        &[vk::Viewport {
                            x: ox as f32,
                            y: oy as f32,
                            width: DPSM_TILE as f32,
                            height: DPSM_TILE as f32,
                            min_depth: 0.0,
                            max_depth: 1.0,
                        }],
                    );
                    d.cmd_set_scissor(
                        cmd,
                        0,
                        &[vk::Rect2D {
                            offset: vk::Offset2D {
                                x: ox as i32,
                                y: oy as i32,
                            },
                            extent: vk::Extent2D {
                                width: DPSM_TILE,
                                height: DPSM_TILE,
                            },
                        }],
                    );
                    self.emit_bucket_draws(
                        d,
                        cmd,
                        bindless,
                        static_arena,
                        skinned_arena,
                        shadow_indirect_buf,
                        stride,
                        buckets,
                        [[0.0; 4]; 4],
                        [lp[0], lp[1], lp[2], 1.0 / rad],
                        sign,
                    );
                }
            }
            d.cmd_end_rendering(cmd);
        }

        let comp = vk::PipelineStageFlags2::COMPUTE_SHADER;
        let rd = vk::AccessFlags2::SHADER_READ;
        cmd_image_barrier2_ex(
            d,
            cmd,
            self.csm.image,
            vk::ImageAspectFlags::DEPTH,
            0,
            1,
            0,
            CSM_LAYERS,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            depth_stage,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
            comp,
            rd,
        );
        cmd_image_barrier2_ex(
            d,
            cmd,
            self.dpsm.image,
            vk::ImageAspectFlags::DEPTH,
            0,
            1,
            0,
            1,
            vk::QUEUE_FAMILY_IGNORED,
            vk::QUEUE_FAMILY_IGNORED,
            vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            depth_stage,
            vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE,
            comp,
            rd,
        );
    }

    #[allow(unsafe_code, clippy::too_many_arguments)]
    fn emit_bucket_draws(
        &self,
        d: &ash::Device,
        cmd: vk::CommandBuffer,
        bindless: &GlobalBindlessTable,
        static_arena: &GeometryArena,
        skinned_arena: &SkinnedGeometryArena,
        shadow_indirect_buf: vk::Buffer,
        stride: u64,
        buckets: &[(u32, u32); SurfaceArchetype::GBUFFER_COUNT],
        light_vp: [[f32; 4]; 4],
        dpsm_pos_inv_rad: [f32; 4],
        hemi_sign: f32,
    ) {
        let mut static_bound = false;
        for (b, &(base, count)) in buckets.iter().enumerate() {
            if count == 0 {
                continue;
            }
            let off = (base as u64) * stride;
            if b == SurfaceArchetype::Skinned as usize {
                let pc = ShadowDepthPc {
                    light_vp,
                    dpsm_pos_inv_rad,
                    flags: [hemi_sign, 0.0, 0.0, 0.0],
                };
                unsafe {
                    d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.skinned_pipe);
                    d.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.skinned_layout,
                        0,
                        &[bindless.descriptor_set],
                        &[],
                    );
                    d.cmd_push_constants(
                        cmd,
                        self.skinned_layout,
                        vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                        0,
                        as_pod_bytes(std::slice::from_ref(&pc)),
                    );
                    d.cmd_bind_vertex_buffers(cmd, 0, &[skinned_arena.vertex_buffer.buffer], &[0]);
                    d.cmd_bind_index_buffer(
                        cmd,
                        skinned_arena.index_buffer.buffer,
                        0,
                        vk::IndexType::UINT32,
                    );
                    d.cmd_draw_indexed_indirect(
                        cmd,
                        shadow_indirect_buf,
                        off,
                        count,
                        stride as u32,
                    );
                }
                static_bound = false;
            } else {
                let is_foliage = b == SurfaceArchetype::FoliageWind as usize;
                let pipe = if is_foliage {
                    self.static_nocull_pipe
                } else {
                    self.static_pipe
                };
                let pc = ShadowDepthPc {
                    light_vp,
                    dpsm_pos_inv_rad,
                    flags: [
                        hemi_sign,
                        if is_foliage { 1.0 } else { 0.0 },
                        if is_foliage { 1.0 } else { 0.0 },
                        0.0,
                    ],
                };
                unsafe {
                    d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipe);
                    d.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.static_layout,
                        0,
                        &[bindless.descriptor_set],
                        &[],
                    );
                    d.cmd_push_constants(
                        cmd,
                        self.static_layout,
                        vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                        0,
                        as_pod_bytes(std::slice::from_ref(&pc)),
                    );
                    if !static_bound {
                        d.cmd_bind_vertex_buffers(
                            cmd,
                            0,
                            &[static_arena.vertex_buffer.buffer],
                            &[0],
                        );
                        d.cmd_bind_index_buffer(
                            cmd,
                            static_arena.index_buffer.buffer,
                            0,
                            vk::IndexType::UINT32,
                        );
                        static_bound = true;
                    }
                    d.cmd_draw_indexed_indirect(
                        cmd,
                        shadow_indirect_buf,
                        off,
                        count,
                        stride as u32,
                    );
                }
            }
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn destroy(&mut self, dev: &ash::Device) {
        self.shadow_ubo.destroy(dev);
        self.dpsm.destroy(dev);
        self.csm.destroy(dev);
        unsafe {
            dev.destroy_sampler(self.sampler, None);
            dev.destroy_pipeline(self.static_pipe, None);
            dev.destroy_pipeline(self.static_nocull_pipe, None);
            dev.destroy_pipeline_layout(self.static_layout, None);
            dev.destroy_pipeline(self.skinned_pipe, None);
            dev.destroy_pipeline_layout(self.skinned_layout, None);
        }
    }
}

fn ortho_lh_zo(l: f32, r: f32, b: f32, t: f32, n: f32, f: f32) -> Matrix4<f32> {
    let mut m = Matrix4::zeros();
    m.m11 = 2.0 / (r - l);
    m.m22 = -2.0 / (t - b); // Vulkan clip Y-down matches `compute_camera_relative_matrices`
    m.m33 = 1.0 / (f - n);
    m.m14 = -(r + l) / (r - l);
    m.m24 = (t + b) / (t - b);
    m.m34 = -n / (f - n);
    m.m44 = 1.0;
    m
}
