use anyhow::{Context, Result};
use core_ids::AssetGuid;
use core_math::{Transform, Vec3};
use core_schema::OffscreenRenderTelemetry;
use engine_pipeline::cook_shd::{compile_default_static_pbr, verify_dual_frontend_shaders};
use engine_render::{
    MaterialParams, RendererConfig, ShaderBinaryPair, VkRenderer, load_dds_texture,
    load_gltf_static_mesh,
};
use engine_runtime::LocalFsProvider;
use serde::Serialize;
use sim_world::{LinearVelocity, RenderMeshBinding, SimConfig, SimWorld};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct OffscreenShotReport {
    pub out_png: String,
    pub png_bytes: usize,
    pub out_telemetry: Option<String>,
    pub out_bboxes: Option<String>,
    pub mesh_path: String,
    pub texture_path: String,
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub flight_recorder_entries: usize,
    pub elapsed_ms: f64,
    pub telemetry: OffscreenRenderTelemetry,
}

#[allow(clippy::disallowed_methods)]
fn monotonic_now() -> std::time::Instant {
    std::time::Instant::now()
}

pub fn resolve_shaders_dir(override_dir: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(dir) = override_dir {
        if dir.is_dir() {
            return Ok(dir);
        }
        anyhow::bail!(
            "specified shaders directory does not exist: {}",
            dir.display()
        );
    }
    let candidates = [
        PathBuf::from("ubuntunux_asset_manager/shaders"),
        PathBuf::from("ubuntunux-engine/ubuntunux_asset_manager/shaders"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ubuntunux_asset_manager/shaders"),
    ];
    for c in candidates {
        if c.join("slang/passes/static_pbr.slang").is_file() {
            return Ok(c);
        }
    }
    anyhow::bail!("could not locate engine shaders directory; pass --shaders-dir explicitly")
}

pub fn run_check_shaders(shaders_dir: Option<PathBuf>) -> Result<()> {
    let dir = resolve_shaders_dir(shaders_dir)?;
    let report = verify_dual_frontend_shaders(&dir)
        .with_context(|| format!("dual-frontend shader check failed in {}", dir.display()))?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

pub struct OffscreenShotArgs {
    pub mesh: String,
    pub texture: String,
    pub resources_dir: PathBuf,
    pub shaders_dir: Option<PathBuf>,
    pub out_png: PathBuf,
    pub out_telemetry: Option<PathBuf>,
    pub out_bboxes: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
    pub ticks: u32,
    pub no_validation: bool,
}

pub fn run_offscreen_shot(args: OffscreenShotArgs) -> Result<()> {
    let shaders_dir = resolve_shaders_dir(args.shaders_dir)?;
    let (vs, fs) = compile_default_static_pbr(&shaders_dir)?;
    let shaders = ShaderBinaryPair {
        vertex_spirv: vs.spirv_words,
        vertex_entry: vs.entry_point,
        fragment_spirv: fs.spirv_words,
        fragment_entry: fs.entry_point,
    };

    let mut vfs = LocalFsProvider::new();
    vfs.add_root(&args.resources_dir);

    let mesh = load_gltf_static_mesh(&vfs, &args.mesh)
        .with_context(|| format!("failed to load glTF mesh '{}'", args.mesh))?;
    let texture = load_dds_texture(&vfs, &args.texture, true)
        .with_context(|| format!("failed to load DDS texture '{}'", args.texture))?;

    let vertex_count = mesh.vertices.len();
    let triangle_count = mesh.indices.len() / 3;
    let mesh_guid = AssetGuid::from_logical_path(&args.mesh);
    let tex_guid = AssetGuid::from_logical_path(&args.texture);
    let mat_guid = AssetGuid::from_logical_path("materials/offscreen_static_pbr.matinst");

    let mut world = SimWorld::new(SimConfig {
        seed: 20_261_227,
        fixed_dt_sec: 1.0 / 60.0,
    });
    let entity = world.spawn_actor("fixture_prop", Some(mesh_guid), Transform::IDENTITY);
    world.insert_component(
        entity,
        LinearVelocity {
            linear: Vec3::zeros(),
            yaw_rate_rad_per_sec: 0.85,
        },
    );
    world.insert_component(
        entity,
        RenderMeshBinding {
            mesh: mesh_guid,
            material: mat_guid,
            local_aabb: mesh.local_aabb,
            transparent: false,
        },
    );

    // Auto-frame the camera using the LH mesh AABB so any fixture fills the viewport cleanly.
    let center = mesh.local_aabb.center();
    let radius = mesh.local_aabb.radius().max(0.15);
    let dist = radius * 3.1;
    let cam = world.camera_mut();
    cam.position = center + Vec3::new(dist * 0.55, dist * 0.35, -dist * 0.85);
    cam.target = center;
    cam.aspect = (args.width.max(1) as f32) / (args.height.max(1) as f32);
    cam.near = (radius * 0.05).max(0.01);
    cam.far = (dist * 20.0).max(50.0);

    world.step_n(args.ticks);
    let packet = world.extract_render_packet(1.0);
    let flight_recorder_entries = world.flight_recorder().len();

    let start = monotonic_now();
    let r_cfg = RendererConfig {
        app_name: "engine_cli_offscreen".to_owned(),
        width: args.width,
        height: args.height,
        enable_validation: !args.no_validation,
        prefer_discrete_gpu: true,
        clear_color: [0.08, 0.10, 0.14, 1.0],
    };
    let mut renderer = VkRenderer::new_headless(&r_cfg, &shaders)?;
    renderer.register_mesh(mesh_guid, &mesh)?;
    renderer.register_texture(tex_guid, &texture)?;
    renderer.register_material(mat_guid, MaterialParams::default(), Some(tex_guid))?;

    let frame = renderer.render_offscreen(&packet)?;
    renderer.shutdown();
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    write_parent_and_bytes(&args.out_png, &frame.png_bytes)?;
    if let Some(tel_path) = &args.out_telemetry {
        let json = serde_json::to_vec_pretty(&frame.telemetry)?;
        write_parent_and_bytes(tel_path, &json)?;
    }
    if let Some(bbox_path) = &args.out_bboxes {
        let json = serde_json::to_vec_pretty(&frame.telemetry.entity_bboxes)?;
        write_parent_and_bytes(bbox_path, &json)?;
    }

    if !args.no_validation
        && (frame.telemetry.validation_error_count > 0
            || frame.telemetry.validation_warning_count > 0)
    {
        anyhow::bail!(
            "Vulkan Validation Layer reported {} error(s) and {} warning(s)",
            frame.telemetry.validation_error_count,
            frame.telemetry.validation_warning_count
        );
    }

    let report = OffscreenShotReport {
        out_png: args.out_png.display().to_string(),
        png_bytes: frame.png_bytes.len(),
        out_telemetry: args.out_telemetry.map(|p| p.display().to_string()),
        out_bboxes: args.out_bboxes.map(|p| p.display().to_string()),
        mesh_path: args.mesh,
        texture_path: args.texture,
        vertex_count,
        triangle_count,
        flight_recorder_entries,
        elapsed_ms,
        telemetry: frame.telemetry,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn write_parent_and_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    fs::write(path, bytes).with_context(|| format!("failed to write {}", path.display()))
}
