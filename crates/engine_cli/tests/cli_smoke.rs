use std::fs;
use std::process::Command;

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_engine_cli")
}

#[test]
fn dump_schemas_outputs_expected_bundle() {
    let out = Command::new(cli_bin())
        .args(["dump-schemas", "--pretty", "false"])
        .output()
        .expect("run dump-schemas");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert!(parsed.get("EngineCommand").is_some());
    assert!(parsed.get("RenderFramePacket").is_some());
    assert!(parsed.get("Diagnostic").is_some());
}

#[test]
fn headless_sim_verifies_determinism_and_reports_hash() {
    let out = Command::new(cli_bin())
        .args([
            "headless-sim",
            "--seed",
            "12345",
            "--actors",
            "16",
            "--ticks",
            "500",
            "--verify-determinism",
        ])
        .output()
        .expect("run headless-sim");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["determinism_verified"], true);
    assert_eq!(parsed["snapshot_restore_verified"], true);
    assert_eq!(parsed["dry_run_isolation_verified"], true);
    assert_eq!(parsed["state_hash_blake3"].as_str().unwrap().len(), 64);
    assert_eq!(
        parsed["opaque_draw_count"].as_u64().unwrap()
            + parsed["transparent_draw_count"].as_u64().unwrap(),
        16
    );
}

#[test]
fn inspect_fixtures_scans_temp_directory_readonly() {
    let temp_dir = std::env::temp_dir().join(format!(
        "ubuntunux_engine_fixture_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&temp_dir);
    fs::create_dir_all(temp_dir.join("meshes")).unwrap();
    fs::create_dir_all(temp_dir.join("textures")).unwrap();
    fs::create_dir_all(temp_dir.join("sound_banks")).unwrap();
    fs::write(temp_dir.join("meshes/cube.gltf"), "{}").unwrap();
    fs::write(temp_dir.join("textures/albedo.dds"), b"DDS").unwrap();
    fs::write(temp_dir.join("sound_banks/step.bank"), "{}").unwrap();

    let out = Command::new(cli_bin())
        .args([
            "inspect-fixtures",
            "--resources-dir",
            temp_dir.to_str().unwrap(),
        ])
        .output()
        .expect("run inspect-fixtures");
    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["read_only"], true);
    assert_eq!(parsed["total_files_scanned"], 3);
    assert_eq!(parsed["counts_by_extension"]["gltf"], 1);
    assert_eq!(parsed["counts_by_extension"]["dds"], 1);
    assert_eq!(parsed["counts_by_extension"]["bank"], 1);
}

#[test]
fn check_shaders_verifies_slang_and_glsl_frontends() {
    let out = Command::new(cli_bin())
        .args(["check-shaders"])
        .output()
        .expect("run check-shaders");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["slang_vertex"]["entry_point"], "vs_main");
    assert_eq!(parsed["slang_fragment"]["entry_point"], "fs_main");
    assert_eq!(parsed["slang_vertex"]["push_constant_bytes"], 96);
    assert_eq!(parsed["glsl_compute"]["push_constant_bytes"], 16);
}

#[test]
fn offscreen_shot_renders_stoneage_fixture_when_available() {
    let fixture =
        std::path::Path::new("/mnt/Workspace/StoneAge/resources/meshes/props/power_stone.gltf");
    if !fixture.is_file() {
        return;
    }
    let out_png = std::env::temp_dir().join(format!("engine_cli_smoke_{}.png", std::process::id()));
    let out = Command::new(cli_bin())
        .args([
            "offscreen-shot",
            "--width",
            "320",
            "--height",
            "180",
            "--out-png",
            out_png.to_str().unwrap(),
        ])
        .output()
        .expect("run offscreen-shot");
    let png_exists = out_png.is_file();
    let _ = fs::remove_file(&out_png);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(png_exists);
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(parsed["telemetry"]["validation_error_count"], 0);
    assert_eq!(parsed["telemetry"]["validation_warning_count"], 0);
    assert_eq!(parsed["telemetry"]["entity_bboxes"][0]["visible"], true);
}
