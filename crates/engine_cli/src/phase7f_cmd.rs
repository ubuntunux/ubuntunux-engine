//! Phase 7-F verification: Native `1.0x` GPU Overlay (`UI`/`swash` Korean TTF/`Sprite2D`/`DebugWire`)
//! on top of `0.67x` internal 3D scene loaded purely via `VirtualAssetIo` (`.scene`/`.hfield`/`.model`/`.matinst`).

use crate::phase7f_scene::{
    build_heightfield_mesh, build_heightfield_shaded_texture, make_unorm_checker_texture,
    mat4_to_cols, region_laplacian_sharpness, standalone_fallback_vfs,
};
use anyhow::Result;
use core_ids::AssetGuid;
use core_math::{Aabb, Transform, Vec3};
use core_schema::{DebugPrimitive, Sprite2dDrawCmd, UiDrawCmd, VirtualAssetIo};
use engine_pipeline::cook_shd::{
    compile_phase7b_core_binaries, compile_phase7f_core_binaries, compile_phase7f_shader_suite,
};
use engine_render::{
    CpuTextureData, DebugWireFeature, DynamicFontAtlas, GlobalFrameUniform, HudTextLabel,
    InstanceDataGpu, KOREAN_FONT_CANDIDATE_PATHS, MaterialDataGpu, MeshArenaSlice, MipSlice,
    NativeOverlayPass, Phase7fShaderBlobs, RenderGraph, SHADING_DEFAULT_LIT, ShaderBinaryPair,
    TextureFormat, UiOverlayFeature, build_debug_wire_vertices, build_procedural_box_mesh,
    build_ui_and_text_overlay_mesh, compute_rgba8_ssim, encode_rgba8_png, load_dds_texture,
    load_gltf_static_mesh, stamp_white_pixel_corner,
};
use engine_runtime::{HotReloadBridge, SceneRuntimeLoader, open_project_vfs};
use serde::Serialize;
use sim_world::{SimConfig, SimWorld};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
struct Phase7fVerifyReport {
    shaders_compiled: usize,
    max_push_constant_bytes: u32,
    shader_diagnostics: usize,
    scene_source: String,
    scene_id: String,
    actors_loaded: usize,
    hfield_loaded: bool,
    reload_generation: u64,
    internal_extent: [u32; 2],
    display_extent: [u32; 2],
    glyphs_emitted: usize,
    debug_wire_vertices: usize,
    ui_indices: usize,
    total_gpu_ms: f64,
    overlay_delta_ssim: f64,
    repeat_golden_ssim: f64,
    hud_region_sharpness_with_overlay: f64,
    hud_region_sharpness_no_overlay: f64,
    vvl_errors: u32,
    vvl_warnings: u32,
}

pub fn run_phase7f_verify(
    project_root: Option<PathBuf>,
    scene_path: Option<String>,
    shaders_dir: Option<PathBuf>,
    out_dir: PathBuf,
) -> Result<()> {
    fs::create_dir_all(&out_dir)?;
    let shaders_root = shaders_dir.unwrap_or_else(|| {
        for cand in [
            PathBuf::from("ubuntunux_asset_manager/shaders"),
            PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager/shaders"),
        ] {
            if cand.is_dir() {
                return cand;
            }
        }
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders")
    });

    // 1. Compile & reflect all 4 Phase 7-F Slang overlay modules.
    let suite = compile_phase7f_shader_suite(&shaders_root)?;
    if suite.shaders_compiled != 4
        || !suite.diagnostics.is_empty()
        || suite.max_push_constant_bytes > 128
    {
        anyhow::bail!(
            "Phase 7-F shader suite failed: count={}, max_pc={}, diags={:?}",
            suite.shaders_compiled,
            suite.max_push_constant_bytes,
            suite.diagnostics
        );
    }
    let b7b = compile_phase7b_core_binaries(&shaders_root)?;
    let b7f = compile_phase7f_core_binaries(&shaders_root)?;

    // 2. Verify RenderGraph declares native 1.0x overlay passes cleanly.
    let (dw, dh, iw, ih) = (640u32, 360u32, 429u32, 241u32);
    let mut rg = RenderGraph::new();
    rg.add_feature(DebugWireFeature {
        enabled: true,
        display_width: dw,
        display_height: dh,
    });
    rg.add_feature(UiOverlayFeature {
        enabled: true,
        display_width: dw,
        display_height: dh,
    });
    if rg.compile().report.execution_order.len() != 2 {
        anyhow::bail!("expected 2 Phase 7-F overlay RenderGraph features");
    }

    // 3. Load `.scene`/`.hfield`/`.model`/`.matinst` purely via VirtualAssetIo.
    let resolved_root = project_root.or_else(|| {
        [PathBuf::from("."), PathBuf::from("../..")]
            .into_iter()
            .find(|p| p.join("assets/scenes/crater_lake_rim.scene").is_file())
    });
    let mem_fallback = standalone_fallback_vfs();
    let project_vfs_opt = if let Some(ref root) = resolved_root {
        Some(open_project_vfs(root)?.0)
    } else {
        None
    };
    let (vfs_ref, scene_rel, scene_source): (&dyn VirtualAssetIo, String, String) =
        if let Some(ref pvfs) = project_vfs_opt {
            let rel =
                scene_path.unwrap_or_else(|| "assets/scenes/crater_lake_rim.scene".to_owned());
            if pvfs.exists(&rel) {
                (pvfs, rel, "project_vfs".to_owned())
            } else {
                (
                    &mem_fallback,
                    "assets/scenes/standalone_demo.scene".to_owned(),
                    "standalone_in_memory_fallback".to_owned(),
                )
            }
        } else {
            (
                &mem_fallback,
                "assets/scenes/standalone_demo.scene".to_owned(),
                "standalone_in_memory_fallback".to_owned(),
            )
        };

    let mut sim_world = SimWorld::new(SimConfig::default());
    let mut loaded = SceneRuntimeLoader::load_from_vfs(vfs_ref, &scene_rel, &mut sim_world)
        .map_err(|e| anyhow::anyhow!(e))?;
    let mut bridge = HotReloadBridge::new();
    bridge.publish(&scene_rel, "scene", "phase7f_reload_test", "vfs://scene");
    let did_reload =
        SceneRuntimeLoader::reload_if_dirty(vfs_ref, &mut bridge, &mut loaded, &mut sim_world)
            .map_err(|e| anyhow::anyhow!(e))?;
    if !did_reload || loaded.reload_generation != 1 {
        anyhow::bail!("HotReloadBridge scene reload did not advance reload_generation to 1");
    }

    // 4. Construct NativeOverlayPass & upload VFS-decoded geometry + display-encoded textures.
    let gb_pair = ShaderBinaryPair {
        vertex_spirv: b7b.standard_vs.spirv_words,
        vertex_entry: b7b.standard_vs.entry_point,
        fragment_spirv: b7b.standard_fs.spirv_words,
        fragment_entry: b7b.standard_fs.entry_point,
    };
    let sp_pair = ShaderBinaryPair {
        vertex_spirv: b7f.sprite_2d_vs.spirv_words,
        vertex_entry: b7f.sprite_2d_vs.entry_point,
        fragment_spirv: b7f.sprite_2d_fs.spirv_words,
        fragment_entry: b7f.sprite_2d_fs.entry_point,
    };
    let dw_pair = ShaderBinaryPair {
        vertex_spirv: b7f.debug_wire_vs.spirv_words,
        vertex_entry: b7f.debug_wire_vs.entry_point,
        fragment_spirv: b7f.debug_wire_fs.spirv_words,
        fragment_entry: b7f.debug_wire_fs.entry_point,
    };
    let blobs = Phase7fShaderBlobs {
        gbuffer_standard: &gb_pair,
        sprite_2d: &sp_pair,
        debug_wire: &dw_pair,
    };
    let mut pass = NativeOverlayPass::new_headless(dw, dh, iw, ih, 32, &blobs)?;

    let cam_pos = Vec3::new(11.0, 7.2, -13.5);
    let view = core_math::look_at_lh(
        &Vec3::zeros(),
        &(Vec3::new(0.0, 1.2, 0.2) - cam_pos),
        &Vec3::y(),
    );
    let proj = core_math::perspective_lh_reverse_z_vk(dw as f32 / dh as f32, 48.0, 0.2, 160.0);
    let vp_cols = mat4_to_cols(&(proj * view));
    let view_cols = mat4_to_cols(&view);
    let frame = GlobalFrameUniform {
        view_proj_cam_rel: vp_cols,
        prev_view_proj_cam_rel: vp_cols,
        view_cam_rel: view_cols,
        sun_dir_intensity: [-0.55, 0.42, 0.72, 1.3],
        camera_world_pos_time: [cam_pos.x, cam_pos.y, cam_pos.z, 1.0],
        jitter_curr_prev: [0.0; 4],
        wind_dir_strength: [1.0, 0.0, 0.2, 0.5],
        screen_size_inv: [iw as f32, ih as f32, 1.0 / iw as f32, 1.0 / ih as f32],
    };

    let mut instances = Vec::new();
    let mut materials = Vec::new();
    let mut draws: Vec<(MeshArenaSlice, u32)> = Vec::new();
    let mut debug_prims = Vec::new();
    let mut selected_aabb: Option<Aabb> = None;

    if let Some(ref hf) = loaded.hfield {
        let sl = pass.append_mesh(&build_heightfield_mesh(hf))?;
        let tex_slot = pass.register_texture(&build_heightfield_shaded_texture(hf))?;
        let mat_idx = materials.len() as u32;
        materials.push(MaterialDataGpu {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            pbr_shading: [0.85, 0.05, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_slot, 1, 2, 0],
            ..Default::default()
        });
        let inst_idx = instances.len() as u32;
        let tf = Transform::from_position(-cam_pos);
        instances.push(InstanceDataGpu {
            camera_relative_model: tf.to_cols_array_2d(),
            prev_camera_relative_model: tf.to_cols_array_2d(),
            bounds_center_radius: [-cam_pos.x, -cam_pos.y, -cam_pos.z, 25.0],
            mesh_material_skin: [mat_idx, 0, 0, 1.0_f32.to_bits()],
            draw_cmd_template: [
                sl.index_count,
                sl.first_index,
                sl.vertex_offset as u32,
                inst_idx,
            ],
        });
        draws.push((sl, inst_idx));
    }

    for (ai, actor) in loaded.actors.iter().enumerate() {
        let mesh = load_gltf_static_mesh(vfs_ref, &actor.mesh_path)
            .unwrap_or_else(|_| build_procedural_box_mesh([0.75, 1.1, 0.75], 1.1));
        let sl = pass.append_mesh(&mesh)?;
        let tex_slot = match actor
            .albedo_texture_path
            .as_deref()
            .and_then(|p| load_dds_texture(vfs_ref, p, false).ok())
        {
            Some(tex) => pass.register_texture(&tex)?,
            None => pass.register_texture(&make_unorm_checker_texture(
                64,
                16,
                if ai == 0 {
                    [238, 198, 96, 255]
                } else {
                    [216, 78, 62, 255]
                },
                [56, 52, 62, 255],
            ))?,
        };
        let mat_idx = materials.len() as u32;
        materials.push(MaterialDataGpu {
            base_color_factor: if ai == 0 {
                [1.0, 0.90, 0.66, 1.0]
            } else {
                [1.0, 0.56, 0.48, 1.0]
            },
            pbr_shading: [0.45, 0.35, 1.0, SHADING_DEFAULT_LIT],
            textures_0: [tex_slot, 1, 2, 0],
            ..Default::default()
        });
        let p = actor.transform.position;
        let inst_idx = instances.len() as u32;
        let tf = Transform::from_position(p - cam_pos);
        instances.push(InstanceDataGpu {
            camera_relative_model: tf.to_cols_array_2d(),
            prev_camera_relative_model: tf.to_cols_array_2d(),
            bounds_center_radius: [p.x - cam_pos.x, p.y - cam_pos.y + 1.0, p.z - cam_pos.z, 2.5],
            mesh_material_skin: [mat_idx, 0, 0, 1.0_f32.to_bits()],
            draw_cmd_template: [
                sl.index_count,
                sl.first_index,
                sl.vertex_offset as u32,
                inst_idx,
            ],
        });
        draws.push((sl, inst_idx));

        let world_aabb = Aabb::new(p + mesh.local_aabb.min, p + mesh.local_aabb.max);
        if ai == 0 {
            selected_aabb = Some(world_aabb);
        } else {
            debug_prims.push(DebugPrimitive::Aabb {
                aabb: world_aabb,
                color_rgba: [1.0, 0.25, 0.2, 0.95],
            });
            debug_prims.push(DebugPrimitive::Sphere {
                center: [p.x, p.y + 1.1, p.z],
                radius: 1.8,
                color_rgba: [0.25, 0.95, 0.95, 0.85],
            });
        }
    }
    debug_prims.push(DebugPrimitive::Line {
        start: [0.0, 0.1, -5.0],
        end: [0.0, 0.1, 4.5],
        color_rgba: [0.35, 1.0, 0.45, 0.95],
    });
    let wire_verts = build_debug_wire_vertices(&debug_prims, cam_pos, selected_aabb);

    // 5. Build native 1.0x UI + swash Korean TTF + Sprite2D overlay.
    let font_path = KOREAN_FONT_CANDIDATE_PATHS
        .iter()
        .find(|p| std::path::Path::new(p).is_file())
        .copied()
        .ok_or_else(|| anyhow::anyhow!("no Korean/Latin system font found"))?;
    let font_bytes = fs::read(font_path)?;
    let atlas_size = 512u32;
    let mut font_atlas = DynamicFontAtlas::from_font_bytes(font_bytes, 0, atlas_size, 18.0)?;
    let inv = 1.0 / atlas_size as f32;
    let white_uv = [
        (atlas_size as f32 - 1.0) * inv,
        (atlas_size as f32 - 1.0) * inv,
        0.0,
        0.0,
    ];
    let ui_cmds = vec![
        UiDrawCmd {
            rect_xywh: [16.0, 14.0, 310.0, 60.0],
            uv_rect: [0.0; 4],
            color_rgba: [0.06, 0.08, 0.14, 0.82],
            texture: None,
            layer: 0,
        },
        UiDrawCmd {
            rect_xywh: [26.0, 50.0, 220.0, 12.0],
            uv_rect: [0.0; 4],
            color_rgba: [0.16, 0.18, 0.22, 0.95],
            texture: None,
            layer: 1,
        },
        UiDrawCmd {
            rect_xywh: [26.0, 50.0, 168.0, 12.0],
            uv_rect: [0.0; 4],
            color_rgba: [0.95, 0.72, 0.18, 1.0],
            texture: None,
            layer: 2,
        },
        UiDrawCmd {
            rect_xywh: [16.0, 312.0, 260.0, 34.0],
            uv_rect: [0.0; 4],
            color_rgba: [0.05, 0.07, 0.12, 0.80],
            texture: None,
            layer: 0,
        },
    ];
    let sprites = vec![Sprite2dDrawCmd {
        position_xy: [262.0, 44.0],
        size_xy: [24.0, 24.0],
        uv_rect: [0.0, 0.0, 1.0, 1.0],
        color_rgba: [0.96, 0.42, 0.24, 0.95],
        texture: AssetGuid::from_logical_path("ui/icon_boss"),
        z_layer: 3,
        y_sort_key: 0.0,
        pixel_snap: true,
    }];
    let labels = vec![
        HudTextLabel {
            text: "황금해머 · 분화구 호수".to_owned(),
            x_px: 26.0,
            y_px: 20.0,
            color_rgba: [1.0, 0.96, 0.84, 1.0],
        },
        HudTextLabel {
            text: "0.67x 3D + 1.0x HUD".to_owned(),
            x_px: 26.0,
            y_px: 318.0,
            color_rgba: [0.76, 0.94, 1.0, 1.0],
        },
    ];
    let (ui_verts, ui_indices, glyphs_emitted) =
        build_ui_and_text_overlay_mesh(&ui_cmds, &sprites, &labels, &mut font_atlas, white_uv);
    let mut atlas_rgba = font_atlas.atlas_rgba8().to_vec();
    let _ = stamp_white_pixel_corner(&mut atlas_rgba, atlas_size);
    let atlas_len = atlas_rgba.len();
    pass.upload_ui_atlas(&CpuTextureData {
        name: "swash_hud_atlas".to_owned(),
        width: atlas_size,
        height: atlas_size,
        format: TextureFormat::Rgba8Unorm,
        mips: vec![MipSlice {
            level: 0,
            width: atlas_size,
            height: atlas_size,
            offset: 0,
            size: atlas_len,
        }],
        bytes: atlas_rgba,
    })?;

    // 6. Execute 0.67x without overlay, with 1.0x overlay, and repeat determinism check.
    let (_rep_no, img_no) = pass.execute_frame(
        &frame,
        &instances,
        &materials,
        &draws,
        &wire_verts,
        &ui_verts,
        &ui_indices,
        false,
    )?;
    let (rep_ov, img_ov) = pass.execute_frame(
        &frame,
        &instances,
        &materials,
        &draws,
        &wire_verts,
        &ui_verts,
        &ui_indices,
        true,
    )?;
    let (_rep_rt, img_rt) = pass.execute_frame(
        &frame,
        &instances,
        &materials,
        &draws,
        &wire_verts,
        &ui_verts,
        &ui_indices,
        true,
    )?;
    pass.shutdown();

    fs::write(
        out_dir.join("scene_067x_no_overlay.png"),
        encode_rgba8_png(&img_no, dw, dh)?,
    )?;
    fs::write(
        out_dir.join("scene_067x_native_1x_overlay.png"),
        encode_rgba8_png(&img_ov, dw, dh)?,
    )?;

    let overlay_delta_ssim = compute_rgba8_ssim(&img_no, &img_ov, dw, dh)?.ssim;
    let repeat_golden_ssim = compute_rgba8_ssim(&img_ov, &img_rt, dw, dh)?.ssim;
    let sharp_ov = region_laplacian_sharpness(&img_ov, dw, 16, 14, 310, 60);
    let sharp_no = region_laplacian_sharpness(&img_no, dw, 16, 14, 310, 60);

    if glyphs_emitted < 10
        || overlay_delta_ssim >= 0.96
        || repeat_golden_ssim < 0.9999
        || sharp_ov <= sharp_no
        || rep_ov.vvl_errors != 0
        || rep_ov.vvl_warnings != 0
    {
        anyhow::bail!(
            "Phase 7-F verification failed: glyphs={glyphs_emitted}, delta_ssim={overlay_delta_ssim:.4}, \
             repeat_ssim={repeat_golden_ssim:.4}, sharp_ov={sharp_ov:.2}, sharp_no={sharp_no:.2}, \
             vvl={}/{}",
            rep_ov.vvl_errors,
            rep_ov.vvl_warnings
        );
    }

    let report = Phase7fVerifyReport {
        shaders_compiled: suite.shaders_compiled,
        max_push_constant_bytes: suite.max_push_constant_bytes,
        shader_diagnostics: suite.diagnostics.len(),
        scene_source,
        scene_id: loaded.scene_id,
        actors_loaded: loaded.actors.len(),
        hfield_loaded: loaded.hfield.is_some(),
        reload_generation: loaded.reload_generation,
        internal_extent: [iw, ih],
        display_extent: [dw, dh],
        glyphs_emitted,
        debug_wire_vertices: rep_ov.debug_wire_vertices,
        ui_indices: rep_ov.ui_indices,
        total_gpu_ms: rep_ov.total_gpu_ms,
        overlay_delta_ssim,
        repeat_golden_ssim,
        hud_region_sharpness_with_overlay: sharp_ov,
        hud_region_sharpness_no_overlay: sharp_no,
        vvl_errors: rep_ov.vvl_errors,
        vvl_warnings: rep_ov.vvl_warnings,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
