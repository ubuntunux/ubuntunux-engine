use anyhow::{Context, Result};
use core_ids::AssetGuid;
use core_math::{Aabb, Transform, Vec3};
use core_schema::{AovDebugMode, TemporalFilmstripReport};
use engine_pipeline::cook_shd::compile_default_static_pbr;
use engine_render::{
    FilmstripTileInput, MaterialParams, RendererConfig, ShaderBinaryPair, VkRenderer,
    build_procedural_box_mesh, build_solid_rgba_texture, compose_filmstrip_grid, encode_rgba8_png,
};
use sim_world::{LinearVelocity, RenderMeshBinding, SimConfig, SimWorld};
use std::fs;
use std::path::{Path, PathBuf};

pub fn parse_aov(raw: &str) -> Result<AovDebugMode> {
    match raw.to_ascii_lowercase().as_str() {
        "lit" => Ok(AovDebugMode::Lit),
        "depth" => Ok(AovDebugMode::Depth),
        "entity_id_mask" | "entity_id" => Ok(AovDebugMode::EntityIdMask),
        "wireframe_bbox" | "bbox" => Ok(AovDebugMode::WireframeBbox),
        other => {
            anyhow::bail!("unsupported AOV '{other}' (lit|depth|entity_id_mask|wireframe_bbox)")
        }
    }
}

pub fn run_capture_filmstrip(
    out_png: PathBuf,
    out_json: Option<PathBuf>,
    aov_raw: &str,
    tile_width: u32,
    tile_height: u32,
) -> Result<()> {
    let aov = parse_aov(aov_raw)?;
    let shaders_dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders");
    let (vs, fs) = compile_default_static_pbr(&shaders_dir)?;
    let shaders = ShaderBinaryPair {
        vertex_spirv: vs.spirv_words,
        vertex_entry: vs.entry_point,
        fragment_spirv: fs.spirv_words,
        fragment_entry: fs.entry_point,
    };

    let mut renderer = VkRenderer::new_headless(
        &RendererConfig {
            width: tile_width,
            height: tile_height,
            enable_validation: true,
            ..RendererConfig::default()
        },
        &shaders,
    )?;
    let mesh_guid = AssetGuid::from_logical_path("meshes/filmstrip_box.proc");
    let tex_guid = AssetGuid::from_logical_path("textures/filmstrip_box.proc");
    let mat_guid = AssetGuid::from_logical_path("materials/filmstrip_box.matinst");
    renderer.register_mesh(mesh_guid, &build_procedural_box_mesh([0.7, 0.9, 0.7], 0.9))?;
    renderer.register_texture(tex_guid, &build_solid_rgba_texture([232, 182, 58, 255]))?;
    renderer.register_material(
        mat_guid,
        MaterialParams {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            roughness: 0.35,
            metallic: 0.65,
            ambient_strength: 1.0,
        },
        Some(tex_guid),
    )?;

    let mut world = SimWorld::new(SimConfig {
        seed: 20261227,
        fixed_dt_sec: 1.0 / 60.0,
    });
    let actor = world.spawn_actor(
        "probe",
        Some(mesh_guid),
        Transform::from_position(Vec3::new(-4.0, 0.0, 0.0)),
    );
    world.insert_component(
        actor,
        LinearVelocity {
            linear: Vec3::new(3.5, 0.0, 0.0),
            yaw_rate_rad_per_sec: 1.2,
        },
    );
    world.insert_component(
        actor,
        RenderMeshBinding {
            mesh: mesh_guid,
            material: mat_guid,
            local_aabb: Aabb::new(Vec3::new(-0.7, 0.0, -0.7), Vec3::new(0.7, 1.8, 0.7)),
            transparent: false,
        },
    );
    let cam = world.camera_mut();
    cam.position = Vec3::new(0.0, 3.2, -9.0);
    cam.target = Vec3::new(0.0, 0.9, 0.0);
    cam.aspect = tile_width as f32 / tile_height.max(1) as f32;

    let mut tiles = Vec::with_capacity(12);
    for idx in 0..12u32 {
        world.step_n(12);
        let pkt = world.extract_render_packet(1.0);
        let (rgba, frame) = renderer.render_offscreen_rgba(&pkt)?;
        tiles.push(FilmstripTileInput {
            tick: world.tick(),
            input_label: if idx < 6 { "FWD" } else { "STRK" }.to_owned(),
            speed_mps: 3.5,
            rgba,
            width: tile_width,
            height: tile_height,
            bboxes: frame.telemetry.entity_bboxes,
        });
    }
    let (validation_error_count, validation_warning_count) = renderer.validation_counts();
    renderer.shutdown();

    let (sheet_rgba, sw, sh, meta) = compose_filmstrip_grid(&tiles, 4, 3, aov)?;
    let png = encode_rgba8_png(&sheet_rgba, sw, sh)?;
    if let Some(p) = out_png.parent() {
        fs::create_dir_all(p)?;
    }
    fs::write(&out_png, &png).with_context(|| format!("failed to write {}", out_png.display()))?;

    let report = TemporalFilmstripReport {
        cols: 4,
        rows: 3,
        sheet_width: sw,
        sheet_height: sh,
        aov_mode: aov,
        out_png: out_png.display().to_string(),
        validation_error_count,
        validation_warning_count,
        tiles: meta,
    };
    if let Some(jp) = out_json {
        if let Some(p) = jp.parent() {
            fs::create_dir_all(p)?;
        }
        fs::write(&jp, serde_json::to_vec_pretty(&report)?)?;
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
