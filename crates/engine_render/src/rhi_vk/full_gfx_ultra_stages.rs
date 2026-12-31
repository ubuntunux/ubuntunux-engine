//! Compute stage builders for `UltraDeferredResources` (decals, GTAO, temporal SSR/SSGI,
//! 19-binding Ultra Deferred Lighting, multi-scatter atmo, 3D cloud noise, froxel, scene mips, AOV).

use crate::rhi::RenderError;
use crate::rhi_vk::cluster_lights::ClusteredLightsGpu;
use crate::rhi_vk::full_gfx_types::FullGraphicsShaderBlobs;
use crate::rhi_vk::full_gfx_ultra_setup::SCENE_HDR_MIPS;
use crate::rhi_vk::gbuffer_targets::GBufferTargets;
use crate::rhi_vk::hiz_culler_ultra::HiZCullerUltra;
use crate::rhi_vk::ibl_probe_ultra::UltraIblProbe;
use crate::rhi_vk::ocean_pass::OceanIfftPass;
use crate::rhi_vk::postfx_setup::PostFxGpuResources;
use crate::rhi_vk::resources::{GpuBuffer, GpuImage};
use crate::rhi_vk::shadow_pass::ShadowAtlasPass;
use crate::rhi_vk::ss_gi_pass::{
    ComputeStage, write_sampled, write_ssbo, write_storage_img, write_ubo,
};
use crate::rhi_vk::volume_image::GpuImage3D;
use ash::vk;
use vk::DescriptorType as DT;

pub(crate) struct UltraSamplers {
    pub nearest: vk::Sampler,
    pub linear: vk::Sampler,
    pub mip: vk::Sampler,
    pub wrap: vk::Sampler,
}

pub(crate) struct UltraCoreStages {
    pub decal_stage: ComputeStage,
    pub gtao_stage: ComputeStage,
    pub ssr_stage: ComputeStage,
    pub ssgi_stage: ComputeStage,
    pub lit_stage: ComputeStage,
}

pub(crate) struct UltraEnvStages {
    pub multiscatter_stage: ComputeStage,
    pub cloud_noise_stage: ComputeStage,
    pub frox_inj_stage: ComputeStage,
    pub frox_int_stage: ComputeStage,
    pub atmo_comp_stage: ComputeStage,
    pub scene_mip_stages: Vec<ComputeStage>,
    pub aov_stage: ComputeStage,
}

fn bind_sampled(
    d: &ash::Device,
    set: vk::DescriptorSet,
    items: &[(u32, vk::Sampler, vk::ImageView)],
) {
    for &(slot, sampler, view) in items {
        write_sampled(d, set, slot, sampler, view);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_core_stages(
    dev: &ash::Device,
    pool: vk::DescriptorPool,
    smp: &UltraSamplers,
    decal_cam_ubo: &GpuBuffer,
    decal_ssbo: &GpuBuffer,
    gi_cam_ubo: &GpuBuffer,
    lit_ubo: &GpuBuffer,
    light_ssbo: &GpuBuffer,
    ultra_params_ubo: &GpuBuffer,
    gbuffer: &GBufferTargets,
    gtao_img: &GpuImage,
    ssr_img: &GpuImage,
    ssr_history: &GpuImage,
    ssgi_img: &GpuImage,
    ssgi_history: &GpuImage,
    lit_img: &GpuImage,
    prev_scene_hdr: &GpuImage,
    shadow: &ShadowAtlasPass,
    ibl: &UltraIblProbe,
    cluster: &ClusteredLightsGpu,
    sh: &FullGraphicsShaderBlobs,
) -> Result<UltraCoreStages, RenderError> {
    let decal_stage = ComputeStage::create(
        dev,
        pool,
        &[
            (0, DT::UNIFORM_BUFFER),
            (1, DT::STORAGE_BUFFER),
            (2, DT::COMBINED_IMAGE_SAMPLER),
            (3, DT::COMBINED_IMAGE_SAMPLER),
            (4, DT::STORAGE_IMAGE),
            (5, DT::STORAGE_IMAGE),
        ],
        32,
        &sh.decal_spv,
        "main",
    )?;
    write_ubo(dev, decal_stage.desc_set, 0, decal_cam_ubo.buffer);
    write_ssbo(dev, decal_stage.desc_set, 1, decal_ssbo.buffer);
    bind_sampled(
        dev,
        decal_stage.desc_set,
        &[
            (2, smp.nearest, gbuffer.depth.view),
            (3, smp.nearest, gbuffer.rt2_normal.view),
        ],
    );
    write_storage_img(dev, decal_stage.desc_set, 4, gbuffer.rt0_albedo.view);
    write_storage_img(dev, decal_stage.desc_set, 5, gbuffer.rt1_material.view);

    let gtao_stage = ComputeStage::create(
        dev,
        pool,
        &[
            (0, DT::UNIFORM_BUFFER),
            (1, DT::COMBINED_IMAGE_SAMPLER),
            (2, DT::COMBINED_IMAGE_SAMPLER),
            (3, DT::STORAGE_IMAGE),
        ],
        32,
        &sh.gtao_spv,
        "main",
    )?;
    write_ubo(dev, gtao_stage.desc_set, 0, gi_cam_ubo.buffer);
    bind_sampled(
        dev,
        gtao_stage.desc_set,
        &[
            (1, smp.nearest, gbuffer.depth.view),
            (2, smp.nearest, gbuffer.rt2_normal.view),
        ],
    );
    write_storage_img(dev, gtao_stage.desc_set, 3, gtao_img.view);

    let ssr_stage = ComputeStage::create(
        dev,
        pool,
        &[
            (0, DT::UNIFORM_BUFFER),
            (1, DT::COMBINED_IMAGE_SAMPLER),
            (2, DT::COMBINED_IMAGE_SAMPLER),
            (3, DT::COMBINED_IMAGE_SAMPLER),
            (4, DT::COMBINED_IMAGE_SAMPLER),
            (5, DT::STORAGE_IMAGE),
            (6, DT::COMBINED_IMAGE_SAMPLER),
            (7, DT::COMBINED_IMAGE_SAMPLER),
        ],
        32,
        &sh.ssr_spv,
        "main",
    )?;
    write_ubo(dev, ssr_stage.desc_set, 0, gi_cam_ubo.buffer);
    write_storage_img(dev, ssr_stage.desc_set, 5, ssr_img.view);
    bind_sampled(
        dev,
        ssr_stage.desc_set,
        &[
            (1, smp.nearest, gbuffer.depth.view),
            (2, smp.mip, prev_scene_hdr.view),
            (3, smp.nearest, gbuffer.rt1_material.view),
            (4, smp.nearest, gbuffer.rt2_normal.view),
            (6, smp.nearest, gbuffer.rt3_velocity.view),
            (7, smp.linear, ssr_history.view),
        ],
    );

    let ssgi_stage = ComputeStage::create(
        dev,
        pool,
        &[
            (0, DT::UNIFORM_BUFFER),
            (1, DT::COMBINED_IMAGE_SAMPLER),
            (2, DT::COMBINED_IMAGE_SAMPLER),
            (3, DT::COMBINED_IMAGE_SAMPLER),
            (4, DT::STORAGE_IMAGE),
            (5, DT::COMBINED_IMAGE_SAMPLER),
            (6, DT::COMBINED_IMAGE_SAMPLER),
        ],
        32,
        &sh.ssgi_spv,
        "main",
    )?;
    write_ubo(dev, ssgi_stage.desc_set, 0, gi_cam_ubo.buffer);
    write_storage_img(dev, ssgi_stage.desc_set, 4, ssgi_img.view);
    bind_sampled(
        dev,
        ssgi_stage.desc_set,
        &[
            (1, smp.nearest, gbuffer.depth.view),
            (2, smp.mip, prev_scene_hdr.view),
            (3, smp.nearest, gbuffer.rt2_normal.view),
            (5, smp.nearest, gbuffer.rt3_velocity.view),
            (6, smp.linear, ssgi_history.view),
        ],
    );

    let lit_stage = ComputeStage::create(
        dev,
        pool,
        &[
            (0, DT::UNIFORM_BUFFER),
            (1, DT::STORAGE_BUFFER),
            (2, DT::COMBINED_IMAGE_SAMPLER),
            (3, DT::COMBINED_IMAGE_SAMPLER),
            (4, DT::COMBINED_IMAGE_SAMPLER),
            (5, DT::COMBINED_IMAGE_SAMPLER),
            (6, DT::COMBINED_IMAGE_SAMPLER),
            (7, DT::COMBINED_IMAGE_SAMPLER),
            (8, DT::COMBINED_IMAGE_SAMPLER),
            (9, DT::COMBINED_IMAGE_SAMPLER),
            (10, DT::COMBINED_IMAGE_SAMPLER),
            (11, DT::STORAGE_IMAGE),
            (12, DT::UNIFORM_BUFFER),
            (13, DT::COMBINED_IMAGE_SAMPLER),
            (14, DT::COMBINED_IMAGE_SAMPLER),
            (15, DT::COMBINED_IMAGE_SAMPLER),
            (16, DT::STORAGE_BUFFER),
            (17, DT::STORAGE_BUFFER),
            (18, DT::UNIFORM_BUFFER),
        ],
        0,
        &sh.deferred_lit_hdr_spv,
        "main",
    )?;
    write_ubo(dev, lit_stage.desc_set, 0, lit_ubo.buffer);
    write_ssbo(dev, lit_stage.desc_set, 1, light_ssbo.buffer);
    write_storage_img(dev, lit_stage.desc_set, 11, lit_img.view);
    write_ubo(dev, lit_stage.desc_set, 12, shadow.shadow_ubo.buffer);
    write_ssbo(dev, lit_stage.desc_set, 16, cluster.counts_ssbo.buffer);
    write_ssbo(dev, lit_stage.desc_set, 17, cluster.indices_ssbo.buffer);
    write_ubo(dev, lit_stage.desc_set, 18, ultra_params_ubo.buffer);
    bind_sampled(
        dev,
        lit_stage.desc_set,
        &[
            (2, smp.nearest, gbuffer.rt0_albedo.view),
            (3, smp.nearest, gbuffer.rt1_material.view),
            (4, smp.nearest, gbuffer.rt2_normal.view),
            (5, smp.nearest, gbuffer.depth.view),
            (6, smp.linear, gtao_img.view),
            (7, smp.linear, ssr_img.view),
            (8, smp.linear, ssgi_img.view),
            (9, ibl.linear_sampler, ibl.irradiance.cube_view),
            (10, ibl.linear_sampler, ibl.prefilter.cube_view),
            (13, shadow.sampler, shadow.csm_view()),
            (14, shadow.sampler, shadow.dpsm_view()),
            (15, ibl.lut_sampler, ibl.brdf_lut.view),
        ],
    );

    Ok(UltraCoreStages {
        decal_stage,
        gtao_stage,
        ssr_stage,
        ssgi_stage,
        lit_stage,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_env_and_aov_stages(
    dev: &ash::Device,
    pool: vk::DescriptorPool,
    smp: &UltraSamplers,
    gi_cam_ubo: &GpuBuffer,
    fog_lights_ssbo: &GpuBuffer,
    gbuffer: &GBufferTargets,
    culler: &HiZCullerUltra,
    shadow: &ShadowAtlasPass,
    ocean: &OceanIfftPass,
    fx: &PostFxGpuResources,
    gtao_img: &GpuImage,
    ssr_img: &GpuImage,
    ssgi_img: &GpuImage,
    lit_img: &GpuImage,
    prev_scene_mip_views: &[vk::ImageView],
    multiscatter_lut: &GpuImage,
    cloud_noise_3d: &GpuImage3D,
    moon_tex: &GpuImage,
    milky_way_tex: &GpuImage,
    froxel_raw: &GpuImage3D,
    froxel_integrated: &GpuImage3D,
    froxel_history: &GpuImage3D,
    sh: &FullGraphicsShaderBlobs,
) -> Result<UltraEnvStages, RenderError> {
    let multiscatter_stage = ComputeStage::create(
        dev,
        pool,
        &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
        0,
        &sh.atmo_multiscatter_spv,
        "main",
    )?;
    write_sampled(
        dev,
        multiscatter_stage.desc_set,
        0,
        smp.linear,
        fx.trans_lut.view,
    );
    write_storage_img(dev, multiscatter_stage.desc_set, 1, multiscatter_lut.view);

    let cloud_noise_stage = ComputeStage::create(
        dev,
        pool,
        &[(0, DT::STORAGE_IMAGE)],
        0,
        &sh.cloud_noise_bake_spv,
        "main",
    )?;
    write_storage_img(dev, cloud_noise_stage.desc_set, 0, cloud_noise_3d.view);

    let frox_inj_stage = ComputeStage::create(
        dev,
        pool,
        &[
            (0, DT::STORAGE_BUFFER),
            (1, DT::STORAGE_IMAGE),
            (2, DT::UNIFORM_BUFFER),
            (3, DT::UNIFORM_BUFFER),
            (4, DT::COMBINED_IMAGE_SAMPLER),
            (5, DT::COMBINED_IMAGE_SAMPLER),
            (6, DT::COMBINED_IMAGE_SAMPLER),
        ],
        64,
        &sh.froxel_inject_spv,
        "main",
    )?;
    write_ssbo(dev, frox_inj_stage.desc_set, 0, fog_lights_ssbo.buffer);
    write_storage_img(dev, frox_inj_stage.desc_set, 1, froxel_raw.view);
    write_ubo(dev, frox_inj_stage.desc_set, 2, gi_cam_ubo.buffer);
    write_ubo(dev, frox_inj_stage.desc_set, 3, shadow.shadow_ubo.buffer);
    bind_sampled(
        dev,
        frox_inj_stage.desc_set,
        &[
            (4, shadow.sampler, shadow.csm_view()),
            (5, smp.wrap, cloud_noise_3d.view),
            (6, smp.linear, froxel_history.view),
        ],
    );

    let frox_int_stage = ComputeStage::create(
        dev,
        pool,
        &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
        16,
        &sh.froxel_integrate_spv,
        "main",
    )?;
    write_sampled(dev, frox_int_stage.desc_set, 0, smp.linear, froxel_raw.view);
    write_storage_img(dev, frox_int_stage.desc_set, 1, froxel_integrated.view);

    let atmo_comp_stage = ComputeStage::create(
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
            (9, DT::COMBINED_IMAGE_SAMPLER),
            (10, DT::COMBINED_IMAGE_SAMPLER),
            (11, DT::COMBINED_IMAGE_SAMPLER),
            (12, DT::COMBINED_IMAGE_SAMPLER),
        ],
        64,
        &sh.atmo_deferred_composite_spv,
        "main",
    )?;
    write_ubo(dev, atmo_comp_stage.desc_set, 0, fx.sky_ubo.buffer);
    write_storage_img(dev, atmo_comp_stage.desc_set, 8, fx.hdr_internal.view);
    bind_sampled(
        dev,
        atmo_comp_stage.desc_set,
        &[
            (1, smp.linear, fx.trans_lut.view),
            (2, smp.linear, fx.irr_lut.view),
            (3, smp.linear, fx.scat_lut.view),
            (4, smp.linear, froxel_integrated.view),
            (5, smp.nearest, gbuffer.depth.view),
            (6, smp.nearest, lit_img.view),
            (7, smp.nearest, gbuffer.rt2_normal.view),
            (9, smp.linear, multiscatter_lut.view),
            (10, smp.wrap, cloud_noise_3d.view),
            (11, smp.linear, moon_tex.view),
            (12, smp.wrap, milky_way_tex.view),
        ],
    );

    let mut scene_mip_stages = Vec::with_capacity((SCENE_HDR_MIPS - 1) as usize);
    for m in 1..SCENE_HDR_MIPS as usize {
        let st = ComputeStage::create(
            dev,
            pool,
            &[(0, DT::COMBINED_IMAGE_SAMPLER), (1, DT::STORAGE_IMAGE)],
            16,
            &sh.scene_color_mips_spv,
            "main",
        )?;
        write_sampled(dev, st.desc_set, 0, smp.linear, prev_scene_mip_views[m - 1]);
        write_storage_img(dev, st.desc_set, 1, prev_scene_mip_views[m]);
        scene_mip_stages.push(st);
    }

    let aov_stage = ComputeStage::create(
        dev,
        pool,
        &[
            (0, DT::COMBINED_IMAGE_SAMPLER),
            (1, DT::COMBINED_IMAGE_SAMPLER),
            (2, DT::COMBINED_IMAGE_SAMPLER),
            (3, DT::COMBINED_IMAGE_SAMPLER),
            (4, DT::COMBINED_IMAGE_SAMPLER),
            (5, DT::COMBINED_IMAGE_SAMPLER),
            (6, DT::COMBINED_IMAGE_SAMPLER),
            (7, DT::COMBINED_IMAGE_SAMPLER),
            (8, DT::COMBINED_IMAGE_SAMPLER),
            (9, DT::COMBINED_IMAGE_SAMPLER),
            (10, DT::COMBINED_IMAGE_SAMPLER),
            (11, DT::COMBINED_IMAGE_SAMPLER),
            (12, DT::COMBINED_IMAGE_SAMPLER),
            (13, DT::COMBINED_IMAGE_SAMPLER),
            (14, DT::STORAGE_IMAGE),
        ],
        16,
        &sh.ultra_aov_view_spv,
        "main",
    )?;
    write_storage_img(dev, aov_stage.desc_set, 14, fx.ldr_c.view);
    bind_sampled(
        dev,
        aov_stage.desc_set,
        &[
            (0, smp.nearest, gbuffer.rt0_albedo.view),
            (1, smp.nearest, gbuffer.rt1_material.view),
            (2, smp.nearest, gbuffer.rt2_normal.view),
            (3, smp.nearest, gbuffer.rt3_velocity.view),
            (4, smp.nearest, gbuffer.depth.view),
            (5, smp.nearest, culler.hiz_pyramid.view),
            (6, shadow.sampler, shadow.csm_view()),
            (7, shadow.sampler, shadow.dpsm_view()),
            (8, smp.linear, gtao_img.view),
            (9, smp.linear, ssr_img.view),
            (10, smp.linear, ssgi_img.view),
            (11, smp.linear, ocean.disp_foam.view),
            (12, smp.linear, froxel_integrated.view),
            (13, smp.linear, fx.bloom_m0.view),
        ],
    );

    Ok(UltraEnvStages {
        multiscatter_stage,
        cloud_noise_stage,
        frox_inj_stage,
        frox_int_stage,
        atmo_comp_stage,
        scene_mip_stages,
        aov_stage,
    })
}
