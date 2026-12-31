//! StoneAge celestial & precomputed atmosphere DDS upload helpers + `CelestialEnvPc` builder.

use crate::assets::{load_dds_texture, load_dds_texture_3d, pack_cloud_and_noise_3d_rgba8};
use crate::rhi::RenderError;
use crate::rhi_vk::context::VkContext;
use crate::rhi_vk::full_gfx_config::FullGraphicsRuntimeConfig;
use crate::rhi_vk::full_gfx_ultra_setup::{CelestialEnvPc, UltraDeferredResources};
use crate::rhi_vk::resources::{GpuImage, to_vk_format};
use crate::rhi_vk::ss_gi_pass::write_sampled_with_layout;
use crate::rhi_vk::volume_image::GpuImage3D;
use ash::vk;
use core_schema::{EnvironmentFrameState, VirtualAssetIo};

fn resolve_vfs_path(vfs: &dyn VirtualAssetIo, rel: &str) -> Option<String> {
    let prefixed = format!("assets/{rel}");
    if vfs.exists(&prefixed) {
        Some(prefixed)
    } else if vfs.exists(rel) {
        Some(rel.to_owned())
    } else {
        None
    }
}

pub(crate) fn build_celestial_env_pc(
    env: &EnvironmentFrameState,
    cfg: &FullGraphicsRuntimeConfig,
) -> CelestialEnvPc {
    let eclipse_progress = if env.eclipse_progress <= 1.5 {
        env.eclipse_progress
    } else {
        cfg.eclipse_progress
    };
    let eclipse_totality = env
        .eclipse_totality
        .max(cfg.eclipse_totality)
        .clamp(0.0, 1.0);
    let moon_phase = env.moon_phase.clamp(0.0, 1.0);
    let wetness = env.wetness.max(cfg.wetness).clamp(0.0, 1.0);
    let rain = env.rain_intensity.max(cfg.rain_intensity).clamp(0.0, 1.0);
    let cloud_override = if cfg.enable_clouds {
        env.cloud_coverage
    } else {
        0.0
    };
    CelestialEnvPc {
        moon_phase,
        eclipse_progress,
        eclipse_totality,
        cloud_coverage_override: cloud_override,
        fog_tint_start: [
            env.fog_tint[0],
            env.fog_tint[1],
            env.fog_tint[2],
            env.fog_start_distance,
        ],
        weather_wind: [wetness, rain, env.wind_direction[0], env.wind_direction[1]],
        ground_bounce_flags: [
            env.ground_bounce_albedo[0],
            env.ground_bounce_albedo[1],
            env.ground_bounce_albedo[2],
            env.wind_speed.max(0.15),
        ],
    }
}

pub(crate) fn upload_celestial_and_atmo_dds(
    ultra: &mut UltraDeferredResources,
    ctx: &VkContext,
    vfs: &dyn VirtualAssetIo,
) -> Result<usize, RenderError> {
    let dev = &ctx.device;
    let mut loaded = 0usize;

    if let Some(path) = resolve_vfs_path(vfs, "textures/sky/moon.dds") {
        let tex = load_dds_texture(vfs, &path, true)?;
        let gpu = GpuImage::upload_texture(ctx, &tex)?;
        write_sampled_with_layout(
            dev,
            ultra.atmo_comp_stage.desc_set,
            11,
            ultra.linear_sampler,
            gpu.view,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        let mut old = std::mem::replace(&mut ultra.moon_tex, gpu);
        old.destroy(dev);
        loaded += 1;
    }
    if let Some(path) = resolve_vfs_path(vfs, "textures/sky/milky_way.dds") {
        let tex = load_dds_texture(vfs, &path, true)?;
        let gpu = GpuImage::upload_texture(ctx, &tex)?;
        write_sampled_with_layout(
            dev,
            ultra.atmo_comp_stage.desc_set,
            12,
            ultra.wrap_sampler,
            gpu.view,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        let mut old = std::mem::replace(&mut ultra.milky_way_tex, gpu);
        old.destroy(dev);
        loaded += 1;
    }
    if let (Some(c_path), Some(n_path)) = (
        resolve_vfs_path(vfs, "textures/precomputed_atmosphere/cloud_3d.dds"),
        resolve_vfs_path(vfs, "textures/precomputed_atmosphere/noise_3d.dds"),
    ) {
        let c3 = load_dds_texture_3d(vfs, &c_path)?;
        let n3 = load_dds_texture_3d(vfs, &n_path)?;
        let packed = pack_cloud_and_noise_3d_rgba8(&c3, &n3)?;
        let gpu = GpuImage3D::upload_bytes(
            ctx,
            packed.width,
            packed.height,
            packed.depth,
            to_vk_format(packed.format),
            &packed.bytes,
        )?;
        write_sampled_with_layout(
            dev,
            ultra.atmo_comp_stage.desc_set,
            10,
            ultra.wrap_sampler,
            gpu.view,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        write_sampled_with_layout(
            dev,
            ultra.frox_inj_stage.desc_set,
            5,
            ultra.wrap_sampler,
            gpu.view,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        let mut old = std::mem::replace(&mut ultra.cloud_noise_3d, gpu);
        old.destroy(dev);
        ultra.cloud_noise_from_dds = true;
        loaded += 2;
    }

    let mut atmo_count = 0usize;
    if let Some(path) = resolve_vfs_path(vfs, "textures/precomputed_atmosphere/transmittance.dds") {
        let tex = load_dds_texture(vfs, &path, false)?;
        let gpu = GpuImage::upload_texture(ctx, &tex)?;
        write_sampled_with_layout(
            dev,
            ultra.atmo_comp_stage.desc_set,
            1,
            ultra.linear_sampler,
            gpu.view,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        if let Some(mut old) = ultra.precomp_trans_lut.replace(gpu) {
            old.destroy(dev);
        }
        atmo_count += 1;
        loaded += 1;
    }
    if let Some(path) = resolve_vfs_path(vfs, "textures/precomputed_atmosphere/irradiance.dds") {
        let tex = load_dds_texture(vfs, &path, false)?;
        let gpu = GpuImage::upload_texture(ctx, &tex)?;
        write_sampled_with_layout(
            dev,
            ultra.atmo_comp_stage.desc_set,
            2,
            ultra.linear_sampler,
            gpu.view,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        if let Some(mut old) = ultra.precomp_irr_lut.replace(gpu) {
            old.destroy(dev);
        }
        atmo_count += 1;
        loaded += 1;
    }
    if let Some(path) = resolve_vfs_path(vfs, "textures/precomputed_atmosphere/scattering.dds") {
        let tex3 = load_dds_texture_3d(vfs, &path)?;
        let gpu = GpuImage3D::upload_bytes(
            ctx,
            tex3.width,
            tex3.height,
            tex3.depth,
            to_vk_format(tex3.format),
            &tex3.bytes,
        )?;
        write_sampled_with_layout(
            dev,
            ultra.atmo_comp_stage.desc_set,
            3,
            ultra.linear_sampler,
            gpu.view,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        if let Some(mut old) = ultra.precomp_scat_lut.replace(gpu) {
            old.destroy(dev);
        }
        atmo_count += 1;
        loaded += 1;
    }
    if atmo_count == 3 {
        ultra.atmo_luts_from_dds = true;
    }
    Ok(loaded)
}
