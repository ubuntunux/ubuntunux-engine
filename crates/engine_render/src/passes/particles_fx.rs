//! GPU Compute Particle & Weapon Ribbon Trail RenderFeature (`Phase 9-B`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use core_math::Vec3;
use sim_world::{CosmeticParticleSeed, WeaponRibbonTrail};

/// `std430` GPU particle state matching `particle_sim.comp` (`80 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct GpuParticleState {
    pub pos_life: [f32; 4],
    pub vel_age: [f32; 4],
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    pub size_flags: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<GpuParticleState>() == 80);

/// `std430` vertex matching `particle_sim.comp` and `fx_translucent.slang` (`48 B`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct FxVertex {
    pub pos_pad: [f32; 4],
    pub uv_mode: [f32; 4],
    pub color: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<FxVertex>() == 48);

/// Push constants for `particle_sim.comp` (`64 B <= 128 B`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct ParticleSimPushConstants {
    pub cam_right: [f32; 4],
    pub cam_up: [f32; 4],
    pub sim_params: [f32; 4],
    pub counts: [u32; 4],
}
const _: () = assert!(std::mem::size_of::<ParticleSimPushConstants>() == 64);

/// Push constants for `fx_translucent.slang` (`64 B <= 128 B`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct FxTranslucentPushConstants {
    pub view_proj_cam_rel: [[f32; 4]; 4],
}
const _: () = assert!(std::mem::size_of::<FxTranslucentPushConstants>() == 64);

/// Converts CPU `CosmeticParticleSeed` spawns into camera-relative GPU particle records.
pub fn build_initial_gpu_particles(
    spawns: &[CosmeticParticleSeed],
    cam_origin: Vec3,
) -> Vec<GpuParticleState> {
    spawns
        .iter()
        .map(|s| {
            let p = s.position - cam_origin;
            GpuParticleState {
                pos_life: [p.x, p.y, p.z, s.lifetime_sec.max(0.05)],
                vel_age: [s.velocity.x, s.velocity.y, s.velocity.z, 0.0],
                color_start: s.color_start,
                color_end: s.color_end,
                size_flags: [s.size_start, s.size_end, s.gravity_scale, 1.0],
            }
        })
        .collect()
}

/// Converts active weapon ribbon trails into camera-relative triangle list [`FxVertex`] quads.
pub fn build_ribbon_trail_vertices(
    trails: &[&WeaponRibbonTrail],
    cam_origin: Vec3,
) -> Vec<FxVertex> {
    let mut out = Vec::new();
    for trail in trails {
        let n = trail.samples.len();
        if n < 2 {
            continue;
        }
        let denom = (n - 1) as f32;
        for i in 0..(n - 1) {
            let a = &trail.samples[i];
            let b = &trail.samples[i + 1];
            let u0 = i as f32 / denom;
            let u1 = (i + 1) as f32 / denom;
            let alpha_a = (1.0 - (a.age_sec / a.max_age_sec).clamp(0.0, 1.0)) * u0.sqrt();
            let alpha_b = (1.0 - (b.age_sec / b.max_age_sec).clamp(0.0, 1.0)) * u1.sqrt();
            let col_a = [
                a.color_rgba[0],
                a.color_rgba[1],
                a.color_rgba[2],
                a.color_rgba[3] * alpha_a,
            ];
            let col_b = [
                b.color_rgba[0],
                b.color_rgba[1],
                b.color_rgba[2],
                b.color_rgba[3] * alpha_b,
            ];
            let ab = a.base_world - cam_origin;
            let at = a.tip_world - cam_origin;
            let bb = b.base_world - cam_origin;
            let bt = b.tip_world - cam_origin;

            let v_ab = FxVertex {
                pos_pad: [ab.x, ab.y, ab.z, 1.0],
                uv_mode: [u0, 0.0, 1.0, 0.0],
                color: col_a,
            };
            let v_at = FxVertex {
                pos_pad: [at.x, at.y, at.z, 1.0],
                uv_mode: [u0, 1.0, 1.0, 0.0],
                color: col_a,
            };
            let v_bt = FxVertex {
                pos_pad: [bt.x, bt.y, bt.z, 1.0],
                uv_mode: [u1, 1.0, 1.0, 0.0],
                color: col_b,
            };
            let v_bb = FxVertex {
                pos_pad: [bb.x, bb.y, bb.z, 1.0],
                uv_mode: [u1, 0.0, 1.0, 0.0],
                color: col_b,
            };
            out.extend_from_slice(&[v_ab, v_at, v_bt, v_ab, v_bt, v_bb]);
        }
    }
    out
}

/// Declarative RenderGraph feature for GPU compute particles & forward translucent ribbon trails.
#[derive(Clone, Copy, Debug)]
pub struct ParticlesFxFeature {
    pub enabled: bool,
    pub max_particles: u32,
}

impl RenderFeature for ParticlesFxFeature {
    fn id(&self) -> &'static str {
        "particles_fx_translucent"
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let count = self.max_particles.max(64);
        let sim_buf = graph.get_or_create_resource(
            "fx_particle_ssbo",
            RgResourceKind::StorageBuffer,
            count,
            1,
            false,
        );
        let vbo = graph.get_or_create_resource(
            "fx_particle_vbo",
            RgResourceKind::StorageBuffer,
            count * 6,
            1,
            false,
        );
        let scene_color = graph.get_or_create_resource(
            "fx_scene_color",
            RgResourceKind::ColorAttachment,
            640,
            360,
            false,
        );
        builder.write(sim_buf, RgUsage::WriteStorage);
        builder.write(vbo, RgUsage::WriteStorage);
        builder.write(scene_color, RgUsage::WriteColor);
    }
}
