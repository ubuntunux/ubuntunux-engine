//! Layer 2 Vulkan 1.3 renderer (`engine_render`).
//!
//! Only `src/rhi_vk/*.rs` may use `unsafe` for Ash Vulkan FFI. All asset decoders
//! consume [`core_schema::VirtualAssetIo`] with zero direct `std::fs` calls.

mod assets;
mod assets_skinned;
mod capture;
mod filmstrip;
pub mod font;
pub mod lod;
pub mod material_instance;
pub mod passes;
mod procedural;
pub mod render_graph;
mod render_graph_types;
pub mod rg_executor;
mod rhi;
pub mod rhi_vk;
pub mod skinning;
pub mod sprite2d;
pub mod ssim;
pub mod ultra_showcase;
pub mod upscaler;

pub use assets::{
    load_dds_texture, load_dds_texture_3d, load_gltf_static_mesh, pack_cloud_and_noise_3d_rgba8,
};
pub use assets_skinned::{
    CpuSkinnedMeshData, SkinnedVertex, load_gltf_anim_clip, load_gltf_skinned_mesh,
    skeleton_data_to_asset,
};
pub use capture::{
    compute_camera_relative_matrices, decode_rgba8_png, encode_rgba8_png, project_entity_bboxes,
};
pub use filmstrip::{FilmstripTileInput, apply_debug_aov, compose_filmstrip_grid};
pub use font::{
    DynamicFontAtlas, ExtractedFontMeta, ExtractedGlyphMeta, GlyphEntry,
    KOREAN_FONT_CANDIDATE_PATHS, s_curve_alpha_lut, stoneage_perceptual_alpha_lut,
};
pub use lod::{CdlodMorph, SseLodSelector, StbnCrossfade, octahedral_decode, octahedral_encode};
pub use material_instance::{ParsedMaterialInstance, parse_matinst_json};
pub use passes::{
    AovChannelMode, AovInspectConfig, AovInspectorFeature, AovPushConstants, AovTargetInfo,
    AovViewType, AtmosphereParams, BloomGodRaysConfig, BloomGodRaysFeature, BokehDofConfig,
    BrunetonAtmosphereFeature, ColorGradeLutPreset, DebugWireFeature, DebugWireVertex,
    DeferredDecalFeature, DeferredDecalGpu, DeferredLightingFeature, DeferredLightingUniform,
    DpsmShadowAtlasLayout, DynamicLightProbeFeature, DynamicSurfaceStampFeature,
    DynamicSurfaceStampRequest, ForwardStylizedFxFeature, FroxelFogConfig,
    FroxelVolumetricFogFeature, FxTranslucentPushConstants, FxVertex, GpuParticleState,
    HudTextLabel, LightDataGpu, LightProbeScheduler, MotionBlurConfig, OceanWaterConfig,
    OceanWaterFeature, ParticleSimPushConstants, ParticlesFxFeature, PhysicalBokehDofFeature,
    Retro16BitConfig, Retro16BitFeature, ScreenSpaceGiConfig, ScreenSpaceGiFeature,
    ShadowCsmDpsmFeature, StandardGraphConfig, StylizedFxConfig, StylizedOutlineConfig,
    StylizedOutlineFeature, TaauRcasConfig, TaauRcasFeature, TexelSnappedCsmCascades,
    TonemapGradeConfig, TonemapGradeFeature, TonemapOperator, UiOverlayFeature,
    VelocityMotionBlurFeature, WaterSurfaceKind, build_color_grade_lut32_rgba16f,
    build_debug_wire_vertices, build_initial_gpu_particles, build_ribbon_trail_vertices,
    build_standard_render_graph, build_texel_snapped_csm_cascades, build_ui_and_text_overlay_mesh,
    coc_from_reverse_z, stamp_white_pixel_corner,
};
pub use procedural::{
    build_procedural_box_mesh, build_procedural_checker_texture, build_procedural_cylinder_mesh,
    build_procedural_hammer_fighter_mesh, build_solid_rgba_texture,
};
pub use render_graph::{
    CompiledPassBarrier, CompiledPassPlan, CompiledRenderGraph, DualResolutionConfig, PassBuilder,
    RenderFeature, RenderGraph, RenderGraphCompileReport, RgAliasSlot, RgAliasingPlan, RgBarrier,
    RgExtentSpace, RgFormat, RgResourceDesc, RgResourceId, RgResourceKind, RgUsage, RgViewDim,
};
pub use rg_executor::{
    LookDevComputeFeature, PresentOrReadbackFeature, ResolveToDisplayFeature,
    RgFrameExecutionStats, RgGpuCommandSink, RgPassExecContext, ScenePbrInternalFeature,
    build_runtime_frame_graph, execute_compiled_graph,
};
pub use rhi::{
    CpuMeshData, CpuTexture3dData, CpuTextureData, MaterialParams, MipSlice, OffscreenFrameResult,
    RenderError, RendererConfig, ShaderBinaryPair, StaticVertex, TextureFormat, WindowFrameMetrics,
};
pub use rhi_vk::stoneage_ultra_constants;
pub use rhi_vk::{
    AovDebugView, CubeImage, DebugWireGpuPipe, DebugWirePushConstants, DeferredLightingPass,
    DeferredPassReport, DynamicCubemapIbl, EnvironmentPassReport, EnvironmentScenePass,
    FullGraphicsFrameExtras, FullGraphicsFrameStats, FullGraphicsRuntimeConfig,
    FullGraphicsShaderBlobs, GBufferFrameReport, GBufferIndirectPass, GBufferPushConstants,
    GlobalFrameUniform, GpuImage3D, InstanceDataGpu, MAX_BINDLESS_TEXTURES, MaterialDataGpu,
    MeshArenaSlice, NativeOverlayPass, OverlayPassReport, ParticlesFxPass, ParticlesFxPassReport,
    Phase7cShaderBlobs, Phase7dShaderBlobs, Phase7eShaderBlobs, Phase7fShaderBlobs,
    Phase9bShaderBlobs, PostFxChainConfig, PostFxChainPass, PostFxPassReport, RenderQualityPreset,
    SHADING_DEFAULT_LIT, SHADING_FOLIAGE, SHADING_STYLIZED_TOON, SHADING_SUBSURFACE_FACE,
    SHADING_UNLIT, Sprite2dGpuPipe, Sprite2dPushConstants, StyledUiQuadGpu, SurfaceArchetype,
    TransferBenchResult, TranslucentDrawRef, UiComponentGpuPipe, UiComponentPushConstants,
    VkRenderer, compute_timestamp_mask, screen_ortho_vk, timestamp_ticks_to_ms,
};
pub use skinning::{
    AnimationPose, BoneDef, BoneSocketDef, FaceAtlasUv, MAX_SKIN_BONES, MasterPoseSync,
    SkeletonAsset, SocketAttachment, attenuate_aim_rear_hemisphere, blend_upper_lower_body,
    evaluate_socket_world_matrix, yaw_quat,
};
pub use sprite2d::{
    Sprite2dBatchMesh, Sprite2dVertex, build_sprite_batch_mesh, build_tile_chunk_mesh,
    sort_sprites_2d,
};
pub use ssim::{SsimReport, compute_rgba8_ssim};
pub use upscaler::{
    RenderUpscaler, TaauRcasUpscaler, UpscalerBackendKind, UpscalerFrameInputs,
    halton_2_3_jitter_ndc,
};

#[cfg(test)]
mod tests {
    use super::*;
    use core_ids::{AssetGuid, EntityId};
    use core_math::{Aabb, Transform, Vec3};
    use core_schema::{
        CameraState, DrawItem, EnvironmentFrameState, InMemoryAssetIo, RenderFramePacket,
    };
    use ddsfile::{AlphaMode, D3D10ResourceDimension, Dds, DxgiFormat, NewDxgiParams};

    fn assert_mesh_outward_cw_winding(mesh: &CpuMeshData) {
        for (ti, tri) in mesh.indices.chunks_exact(3).enumerate() {
            let v0 = mesh.vertices[tri[0] as usize];
            let v1 = mesh.vertices[tri[1] as usize];
            let v2 = mesh.vertices[tri[2] as usize];
            let p0 = Vec3::from(v0.position);
            let p1 = Vec3::from(v1.position);
            let p2 = Vec3::from(v2.position);
            let avg_n = Vec3::from(v0.normal) + Vec3::from(v1.normal) + Vec3::from(v2.normal);
            let cross = (p1 - p0).cross(&(p2 - p0));
            assert!(
                cross.dot(&avg_n) > 0.0,
                "{} triangle {ti} has inverted winding: cross={cross:?}, n={avg_n:?}",
                mesh.name
            );
        }
    }

    #[test]
    fn procedural_meshes_have_outward_clockwise_winding() {
        assert_mesh_outward_cw_winding(&build_procedural_box_mesh([0.5, 0.5, 0.5], 0.5));
        assert_mesh_outward_cw_winding(&build_procedural_cylinder_mesh(4.0, 0.2, 0.0, 16));
        assert_mesh_outward_cw_winding(&build_procedural_hammer_fighter_mesh([0.45, 0.95, 0.45]));
    }

    #[test]
    fn project_entity_bboxes_distinguishes_visible_and_behind_camera() {
        let cam = CameraState {
            position: Vec3::new(0.0, 2.0, -6.0),
            target: Vec3::new(0.0, 1.0, 0.0),
            up: Vec3::new(0.0, 1.0, 0.0),
            fov_deg: 60.0,
            near: 0.1,
            far: 200.0,
            aspect: 16.0 / 9.0,
        };
        let guid = AssetGuid::from_logical_path("meshes/box.gltf");
        let packet = RenderFramePacket {
            tick: 1,
            alpha: 1.0,
            camera: cam,
            environment: EnvironmentFrameState::default(),
            opaque_draws: vec![
                DrawItem {
                    entity: EntityId::new(0, 1),
                    mesh: guid,
                    material: guid,
                    world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    prev_world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    camera_relative_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    prev_camera_relative_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    world_aabb: Aabb::new(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0)),
                    skin_offset: None,
                    skin_count: 0,
                },
                DrawItem {
                    entity: EntityId::new(1, 1),
                    mesh: guid,
                    material: guid,
                    world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    prev_world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    camera_relative_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    prev_camera_relative_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    world_aabb: Aabb::new(Vec3::new(-1.0, 0.0, -20.0), Vec3::new(1.0, 2.0, -18.0)),
                    skin_offset: None,
                    skin_count: 0,
                },
            ],
            transparent_draws: Vec::new(),
            skin_matrices: Vec::new(),
            ui_primitives: Vec::new(),
            debug_primitives: Vec::new(),
            sprites_2d: Vec::new(),
            tile_chunks_2d: Vec::new(),
            lookdev: core_schema::LookDevPostFxSettings::default(),
            halton_jitter_px: [0.0, 0.0],
        };

        let bboxes = project_entity_bboxes(&packet, 1280, 720);
        assert_eq!(bboxes.len(), 2);
        assert!(bboxes[0].visible);
        assert!(bboxes[0].width > 10.0 && bboxes[0].height > 10.0);
        assert!(!bboxes[1].visible);
    }

    #[test]
    fn load_dds_texture_decodes_synthetic_bc1_and_upgrades_srgb() {
        let mut dds = Dds::new_dxgi(NewDxgiParams {
            height: 4,
            width: 4,
            depth: None,
            format: DxgiFormat::BC1_UNorm,
            mipmap_levels: Some(1),
            array_layers: None,
            caps2: None,
            is_cubemap: false,
            resource_dimension: D3D10ResourceDimension::Texture2D,
            alpha_mode: AlphaMode::Unknown,
        })
        .unwrap();
        dds.data = vec![0u8; 8];
        let mut raw = Vec::new();
        dds.write(&mut raw).unwrap();

        let mut io = InMemoryAssetIo::new();
        io.insert("textures/test_bc1.dds", raw).unwrap();

        let tex = load_dds_texture(&io, "textures/test_bc1.dds", true).unwrap();
        assert_eq!(tex.format, TextureFormat::Bc1RgbaSrgb);
        assert_eq!(tex.width, 4);
        assert_eq!(tex.height, 4);
        assert_eq!(tex.mips.len(), 1);
    }

    #[test]
    fn loads_real_stoneage_converted_dx10_dds_if_present() {
        let base = std::path::Path::new("../../assets");
        if !base
            .join("textures/precomputed_atmosphere/cloud_3d.dds")
            .is_file()
        {
            return;
        }
        let mut io = InMemoryAssetIo::new();
        for rel in [
            "textures/precomputed_atmosphere/transmittance.dds",
            "textures/precomputed_atmosphere/irradiance.dds",
            "textures/precomputed_atmosphere/scattering.dds",
            "textures/precomputed_atmosphere/cloud_3d.dds",
            "textures/precomputed_atmosphere/noise_3d.dds",
            "textures/sky/moon.dds",
            "textures/sky/milky_way.dds",
        ] {
            let bytes = std::fs::read(base.join(rel)).expect("read dds");
            io.insert(rel, bytes).unwrap();
        }
        let t = load_dds_texture(
            &io,
            "textures/precomputed_atmosphere/transmittance.dds",
            false,
        )
        .unwrap();
        assert_eq!(
            (t.width, t.height, t.format),
            (256, 64, TextureFormat::Rgba32Float)
        );
        let irr =
            load_dds_texture(&io, "textures/precomputed_atmosphere/irradiance.dds", false).unwrap();
        assert_eq!(
            (irr.width, irr.height, irr.format),
            (64, 16, TextureFormat::Rgba32Float)
        );
        let sc =
            load_dds_texture_3d(&io, "textures/precomputed_atmosphere/scattering.dds").unwrap();
        assert_eq!(
            (sc.width, sc.height, sc.depth, sc.format),
            (256, 128, 32, TextureFormat::Rgba32Float)
        );
        let c3 = load_dds_texture_3d(&io, "textures/precomputed_atmosphere/cloud_3d.dds").unwrap();
        let n3 = load_dds_texture_3d(&io, "textures/precomputed_atmosphere/noise_3d.dds").unwrap();
        assert_eq!(
            (c3.width, c3.height, c3.depth, c3.format),
            (128, 128, 128, TextureFormat::R32Float)
        );
        let packed = pack_cloud_and_noise_3d_rgba8(&c3, &n3).unwrap();
        assert_eq!(packed.format, TextureFormat::Rgba8Unorm);
        assert_eq!(packed.bytes.len(), 128 * 128 * 128 * 4);
        assert!(load_dds_texture(&io, "textures/sky/moon.dds", true).is_ok());
        assert!(load_dds_texture(&io, "textures/sky/milky_way.dds", true).is_ok());
    }

    #[test]
    fn phase3_render_graph_lod_skinning_sprite2d_and_ssim_work() {
        // 1. RenderGraph compiles sub-ms, synthesizes barriers, and culls toggled features.
        let mut graph = build_standard_render_graph(&StandardGraphConfig::default());
        let compiled_a = graph.compile();
        assert!(compiled_a.report.execution_order.len() >= 8);
        assert!(compiled_a.report.barriers_synthesized >= 4);
        assert!(compiled_a.report.compile_time_us < 10_000.0);
        assert!(graph.set_feature_enabled("fft_ocean_rain_ripples", false));
        let compiled_b = graph.compile();
        assert!(
            compiled_b
                .report
                .culled_features
                .contains(&"fft_ocean_rain_ripples".to_owned())
        );
        assert!(
            compiled_b.resources.len() < compiled_a.resources.len(),
            "culled feature must not leave stale resources: a={}, b={}",
            compiled_a.resources.len(),
            compiled_b.resources.len()
        );

        // 2. SSE ±10% hysteresis deadband, STBN complementary crossfade, CDLOD morph, octahedral roundtrip.
        let sel = SseLodSelector::default();
        assert_eq!(sel.select_lod(11.5, 0), 0); // inside deadband [10.8, 13.2] stays at LOD0
        assert_eq!(sel.select_lod(10.0, 0), 1); // drops below 10.8 -> LOD1
        assert_eq!(sel.select_lod(12.5, 1), 1); // stays at LOD1 until > 13.2
        assert_eq!(sel.select_lod(13.5, 1), 0);
        let stbn = StbnCrossfade::default();
        let (old_v, new_v) = stbn.dither_pair(0.16, 17, 23, 5);
        assert_ne!(old_v, new_v);
        let cdlod = CdlodMorph {
            morph_start_m: 10.0,
            morph_end_m: 20.0,
        };
        assert!((cdlod.compute_morph_factor(15.0) - 0.5).abs() < 1e-5);
        let n = [0.25_f32, -0.6, 0.76];
        let enc = octahedral_encode(n);
        let dec = octahedral_decode(enc);
        let orig = Vec3::from(n).normalize();
        assert!((Vec3::from(dec) - orig).magnitude() < 1e-4);

        // 3. 65-bone skeleton cap, Master-Pose sync, weapon socket & rear aim attenuation.
        let bones = vec![
            BoneDef {
                name: "root".to_owned(),
                parent_index: None,
                rest_local: Transform::IDENTITY,
                inverse_bind: core_math::Mat4::identity().data.0,
                is_upper_body: false,
            },
            BoneDef {
                name: "hand_r".to_owned(),
                parent_index: Some(0),
                rest_local: Transform::from_position(Vec3::new(0.4, 1.1, 0.2)),
                inverse_bind: core_math::Mat4::identity().data.0,
                is_upper_body: true,
            },
        ];
        let skel = SkeletonAsset::from_bones("hero_rig", bones);
        let mut pose = skel.rest_pose();
        pose.local_transforms[1].rotation = *yaw_quat(0.4);
        let mut sync = MasterPoseSync::default();
        sync.update_from_master(&skel, &pose);
        assert_eq!(sync.copy_for_follower().len(), 2);
        let sock = BoneSocketDef {
            socket_name: "hand_r_weapon".to_owned(),
            bone_name: "hand_r".to_owned(),
            local_offset: Transform::from_position(Vec3::new(0.0, 0.0, 0.6)),
        };
        let ws = evaluate_socket_world_matrix(
            &core_math::Mat4::identity(),
            &skel,
            &sync.master_model_matrices,
            &sock,
        )
        .expect("socket resolves");
        assert!(ws[(2, 3)] > 0.2);
        assert!(attenuate_aim_rear_hemisphere(Vec3::z(), Vec3::z(), 1.0) > 0.9);
        assert_eq!(
            attenuate_aim_rear_hemisphere(Vec3::z(), -Vec3::z(), 1.0),
            0.0
        );
        let face = FaceAtlasUv::from_indices(1, 2, 4, 2);
        assert!(face.mouth_uv_rect[1] >= 0.5);

        // 4. 2D SpriteBatch/TileChunk sort & batching + SSIM regression comparator.
        let tex_guid = AssetGuid::from_logical_path("sprites/icons.png");
        let batch = build_sprite_batch_mesh(&[
            core_schema::Sprite2dDrawCmd {
                position_xy: [10.4, 20.6],
                size_xy: [16.0, 16.0],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                color_rgba: [1.0; 4],
                texture: tex_guid,
                z_layer: 2,
                y_sort_key: 5.0,
                pixel_snap: true,
            },
            core_schema::Sprite2dDrawCmd {
                position_xy: [0.0, 0.0],
                size_xy: [16.0, 16.0],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                color_rgba: [1.0; 4],
                texture: tex_guid,
                z_layer: 1,
                y_sort_key: 1.0,
                pixel_snap: true,
            },
        ]);
        assert_eq!(batch.draw_count, 2);
        assert_eq!(batch.vertices[0].position[0], 0.0);
        assert_eq!(batch.vertices[4].position, [10.0, 21.0, 0.02]);

        let tile_mesh = build_tile_chunk_mesh(
            &core_schema::TileChunk2d {
                origin_xy: [0.0, 0.0],
                tile_size_px: 16.0,
                width: 2,
                height: 2,
                z_layer: 0,
                tileset: tex_guid,
                tile_indices: vec![1, 0, 2, 3],
            },
            4,
            4,
        );
        assert_eq!(tile_mesh.draw_count, 3);

        let img_a = vec![128u8; 16 * 16 * 4];
        let mut img_b = img_a.clone();
        let exact = compute_rgba8_ssim(&img_a, &img_b, 16, 16).unwrap();
        assert!((exact.ssim - 1.0).abs() < 1e-6);
        img_b[0] = 200;
        let diff = compute_rgba8_ssim(&img_a, &img_b, 16, 16).unwrap();
        assert!(diff.ssim < 1.0 && diff.ssim > 0.9);
        assert!(coc_from_reverse_z(0.5, 0.02, 0.5) > 0.0);
    }
}
