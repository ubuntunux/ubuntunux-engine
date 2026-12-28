//! Phase 8-A verification: headless Blender 5.3.1 rig + 3 split shared clips + embedded clip
//! + `.model`/`.scene`/`.hfield`/`.fx`/`.scenario` round-trip through Rust glTF skinned decoder.

use anyhow::{Context, Result};
use core_math::Mat4;
use engine_render::{load_gltf_anim_clip, load_gltf_skinned_mesh, skeleton_data_to_asset};
use engine_runtime::{AssetLayerStack, SceneRuntimeLoader, open_project_vfs};
use serde::Serialize;
use sim_world::{SimConfig, SimWorld};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Serialize)]
struct Phase8aVerifyReport {
    rig_bones: usize,
    vertices_decoded: usize,
    indices_decoded: usize,
    has_tangents: bool,
    max_weight_sum_err: f32,
    min_ibm_determinant: f32,
    max_rest_skin_err: f32,
    embedded_clips_count: usize,
    split_clips_loaded: Vec<String>,
    attack_marker_count: usize,
    attack_has_ranged_hit: bool,
    animated_bone_delta: f32,
    scene_hfield_loaded: bool,
    model_colliders: usize,
    model_has_camera_collider: bool,
    model_sockets: usize,
}

fn find_smoke_script() -> Result<PathBuf> {
    let candidates = [
        PathBuf::from(
            "ubuntunux_asset_manager/blender_addon_v2/tests/blender_phase8a_rig_smoke.py",
        ),
        PathBuf::from(
            "ubuntunux-engine/ubuntunux_asset_manager/blender_addon_v2/tests/blender_phase8a_rig_smoke.py",
        ),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "../../ubuntunux_asset_manager/blender_addon_v2/tests/blender_phase8a_rig_smoke.py",
        ),
    ];
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .context("could not find blender_phase8a_rig_smoke.py")
}

pub fn run_phase8a_verify(out_dir: PathBuf) -> Result<()> {
    fs::create_dir_all(&out_dir)?;
    let layer_dir = out_dir.join("rig_layer");
    if layer_dir.exists() {
        fs::remove_dir_all(&layer_dir)?;
    }
    let script = find_smoke_script()?;

    // 1. Run headless Blender 5.3.1 exporter smoke inside a clean LayerExportContext layer.
    let status = Command::new("blender")
        .args([
            "--background",
            "--python",
            script.to_str().context("non-utf8 script path")?,
            "--",
            "--out-layer",
            layer_dir.to_str().context("non-utf8 layer path")?,
        ])
        .output()
        .context("failed to execute headless blender")?;
    if !status.status.success() {
        anyhow::bail!(
            "blender_phase8a_rig_smoke failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&status.stdout),
            String::from_utf8_lossy(&status.stderr)
        );
    }

    // 2. Validate layer manifest & open VirtualAssetIo.
    let stack = AssetLayerStack::discover_upward(&layer_dir)?
        .context("generated rig_layer missing asset_layer.json")?;
    if stack.layers().len() != 1 {
        anyhow::bail!(
            "expected 1 layer in rig_layer, got {}",
            stack.layers().len()
        );
    }
    let (vfs, _) = open_project_vfs(&layer_dir)?;

    // 3. Decode skinned mesh with MikkTSpace tangents, weights, and inverseBindMatrices.
    let skinned = load_gltf_skinned_mesh(&vfs, "assets/meshes/test_fighter.gltf")?;
    if !skinned.has_tangents {
        anyhow::bail!("test_fighter.gltf is missing MikkTSpace TANGENT attribute");
    }
    if skinned.skeleton.bones.len() != 5 {
        anyhow::bail!("expected 5 bones, got {}", skinned.skeleton.bones.len());
    }
    if skinned.vertices.is_empty() || skinned.indices.is_empty() {
        anyhow::bail!("decoded skinned mesh is empty");
    }
    let mut max_weight_sum_err = 0.0_f32;
    for v in &skinned.vertices {
        let s = v.weights[0] + v.weights[1] + v.weights[2] + v.weights[3];
        max_weight_sum_err = max_weight_sum_err.max((s - 1.0).abs());
    }
    let mut min_ibm_det = f32::INFINITY;
    for b in &skinned.skeleton.bones {
        let det = Mat4::from(b.inverse_bind).determinant();
        min_ibm_det = min_ibm_det.min(det);
    }
    let skel_asset = skeleton_data_to_asset(&skinned.skeleton);
    let rest_pose = skel_asset.rest_pose();
    let (_, rest_skin_mats) = skel_asset.evaluate_skin_matrices(&rest_pose);
    let mut max_rest_skin_err = 0.0_f32;
    for m in &rest_skin_mats {
        for (c, col) in m.iter().enumerate() {
            for (r, &val) in col.iter().enumerate() {
                let target = if r == c { 1.0 } else { 0.0 };
                max_rest_skin_err = max_rest_skin_err.max((val - target).abs());
            }
        }
    }

    // 4. Decode embedded-animation skinned mesh.
    let embedded = load_gltf_skinned_mesh(&vfs, "assets/meshes/test_fighter_embedded.gltf")?;
    if embedded.embedded_clips.is_empty() {
        anyhow::bail!("test_fighter_embedded.gltf contained zero embedded animation clips");
    }

    // 5. Decode all 3 split shared clips + .anim.json sidecar event markers.
    let mut split_clips_loaded = Vec::new();
    let mut attack_marker_count = 0usize;
    let mut attack_has_ranged_hit = false;
    let mut animated_bone_delta = 0.0_f32;
    for clip_id in ["idle", "walk", "attack_heavy"] {
        let clips = load_gltf_anim_clip(
            &vfs,
            &format!("assets/animations/{clip_id}.gltf"),
            Some(&format!("assets/animations/{clip_id}.anim.json")),
        )?;
        let clip = clips
            .first()
            .with_context(|| format!("split clip '{clip_id}' had zero animations"))?;
        if clip.channels.is_empty() {
            anyhow::bail!("split clip '{clip_id}' had zero channels");
        }
        if clip_id == "attack_heavy" {
            attack_marker_count = clip.markers.len();
            attack_has_ranged_hit = clip
                .markers
                .iter()
                .any(|m| m.tag == "hit" && m.duration_sec > 0.05);
            // Measure rotation delta on animated upper_arm_r or chest vs rest.
            for ch in &clip.channels {
                if let Some(first) = ch.rotations_xyzw.first() {
                    for q in &ch.rotations_xyzw {
                        let dot =
                            (first[0] * q[0] + first[1] * q[1] + first[2] * q[2] + first[3] * q[3])
                                .abs()
                                .min(1.0);
                        animated_bone_delta = animated_bone_delta.max(1.0 - dot);
                    }
                }
            }
        }
        split_clips_loaded.push(clip.clip_id.clone());
    }

    // 6. Load generated .scene + .hfield + .model via SceneRuntimeLoader.
    let mut sim_world = SimWorld::new(SimConfig::default());
    let loaded = SceneRuntimeLoader::load_from_vfs(
        &vfs,
        "assets/scenes/test_rig_arena.scene",
        &mut sim_world,
    )
    .map_err(|e| anyhow::anyhow!(e))?;
    let actor = loaded
        .actors
        .first()
        .context("test_rig_arena.scene missing actor")?;
    let model_has_camera_collider = actor.colliders.iter().any(|c| c.layer == "camera");

    if max_weight_sum_err > 1e-3
        || min_ibm_det <= 0.0
        || max_rest_skin_err > 1e-3
        || !attack_has_ranged_hit
        || animated_bone_delta < 0.05
        || loaded.hfield.is_none()
        || !model_has_camera_collider
        || actor.sockets.is_empty()
    {
        anyhow::bail!(
            "Phase 8-A verification assertions failed: w_err={max_weight_sum_err:.5}, \
             min_det={min_ibm_det:.5}, rest_err={max_rest_skin_err:.5}, \
             ranged_hit={attack_has_ranged_hit}, anim_delta={animated_bone_delta:.4}, \
             hfield={}, cam_col={model_has_camera_collider}, sockets={}",
            loaded.hfield.is_some(),
            actor.sockets.len()
        );
    }

    let report = Phase8aVerifyReport {
        rig_bones: skinned.skeleton.bones.len(),
        vertices_decoded: skinned.vertices.len(),
        indices_decoded: skinned.indices.len(),
        has_tangents: skinned.has_tangents,
        max_weight_sum_err,
        min_ibm_determinant: min_ibm_det,
        max_rest_skin_err,
        embedded_clips_count: embedded.embedded_clips.len(),
        split_clips_loaded,
        attack_marker_count,
        attack_has_ranged_hit,
        animated_bone_delta,
        scene_hfield_loaded: loaded.hfield.is_some(),
        model_colliders: actor.colliders.len(),
        model_has_camera_collider,
        model_sockets: actor.sockets.len(),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
