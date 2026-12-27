use core_schema::{AssetLayerError, VirtualAssetIo};
use engine_runtime::{AssetLayerStack, open_project_vfs};
use std::fs;
use std::path::{Path, PathBuf};

fn temp_dir(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("ubuntunux_layer_test_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn layer_stack_resolves_game_override_and_engine_fallback() {
    let root = temp_dir("overlay");
    let engine = root.join("engine");
    let game = root.join("game");

    write_file(
        &engine.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "test_engine",
            "kind": "engine",
            "mounts": [
                {"prefix": "assets", "dir": "assets"},
                {"prefix": "shaders", "dir": "shaders"}
            ],
            "parents": []
        }"#,
    );
    write_file(
        &game.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "test_game",
            "kind": "game",
            "mounts": [
                {"prefix": "assets", "dir": "assets"},
                {"prefix": "game_data", "dir": "game_data"}
            ],
            "parents": ["../engine"],
            "allowed_overrides": ["assets/shared.txt"]
        }"#,
    );
    write_file(&engine.join("assets/only_engine.txt"), "from_engine");
    write_file(&engine.join("assets/shared.txt"), "engine_version");
    write_file(&game.join("assets/shared.txt"), "game_version");
    write_file(&game.join("assets/only_game.txt"), "from_game");
    write_file(&engine.join("shaders/base.slang"), "// shader");

    let stack = AssetLayerStack::discover(&game).unwrap();
    assert_eq!(stack.layer_ids(), vec!["test_game", "test_engine"]);
    assert!(!stack.is_legacy());

    let vfs = stack.build_local_fs();
    assert_eq!(
        vfs.read_bytes("assets/only_engine.txt").unwrap(),
        b"from_engine"
    );
    assert_eq!(
        vfs.read_bytes("assets/shared.txt").unwrap(),
        b"game_version"
    );
    assert_eq!(
        vfs.read_bytes("assets/only_game.txt").unwrap(),
        b"from_game"
    );
    assert_eq!(vfs.read_bytes("shaders/base.slang").unwrap(), b"// shader");

    let (shared_layer, shared_abs) = stack.resolve("assets/shared.txt").unwrap();
    assert_eq!(shared_layer, "test_game");
    assert_eq!(
        stack.logical_path_for(&shared_abs).unwrap(),
        ("test_game".to_owned(), "assets/shared.txt".to_owned())
    );

    let (eng_layer, eng_abs) = stack.resolve("assets/only_engine.txt").unwrap();
    assert_eq!(eng_layer, "test_engine");
    assert_eq!(
        stack.logical_path_for(&eng_abs).unwrap(),
        (
            "test_engine".to_owned(),
            "assets/only_engine.txt".to_owned()
        )
    );

    // Upward discovery from a nested subdir finds the game manifest.
    let nested = game.join("assets/sub");
    fs::create_dir_all(&nested).unwrap();
    let up = AssetLayerStack::discover_upward(&nested).unwrap().unwrap();
    assert_eq!(up.layer_ids(), vec!["test_game", "test_engine"]);

    // open_project_vfs fallback without a manifest uses plain root mount.
    let plain = root.join("plain");
    write_file(&plain.join("hello.txt"), "plain_data");
    let (plain_vfs, plain_stack) = open_project_vfs(&plain).unwrap();
    assert!(plain_stack.is_none());
    assert_eq!(plain_vfs.read_bytes("hello.txt").unwrap(), b"plain_data");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn layer_stack_rejects_invalid_graphs() {
    let root = temp_dir("errors");

    // Missing parent
    let missing = root.join("missing_parent");
    write_file(
        &missing.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "child",
            "kind": "game",
            "mounts": [{"prefix": "assets", "dir": "assets"}],
            "parents": ["../nope"]
        }"#,
    );
    assert!(matches!(
        AssetLayerStack::discover(&missing),
        Err(AssetLayerError::NotFound { .. })
    ));

    // Cycle
    let cyc_a = root.join("cyc_a");
    let cyc_b = root.join("cyc_b");
    write_file(
        &cyc_a.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "cyc_a",
            "kind": "game",
            "mounts": [{"prefix": "assets", "dir": "assets"}],
            "parents": ["../cyc_b"]
        }"#,
    );
    write_file(
        &cyc_b.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "cyc_b",
            "kind": "game",
            "mounts": [{"prefix": "assets", "dir": "assets"}],
            "parents": ["../cyc_a"]
        }"#,
    );
    assert!(matches!(
        AssetLayerStack::discover(&cyc_a),
        Err(AssetLayerError::Cycle { .. })
    ));

    // Duplicate layer_id
    let dup_a = root.join("dup_a");
    let dup_b = root.join("dup_b");
    write_file(
        &dup_a.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "same_id",
            "kind": "game",
            "mounts": [{"prefix": "assets", "dir": "assets"}],
            "parents": ["../dup_b"]
        }"#,
    );
    write_file(
        &dup_b.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "same_id",
            "kind": "engine",
            "mounts": [{"prefix": "assets", "dir": "assets"}]
        }"#,
    );
    assert!(matches!(
        AssetLayerStack::discover(&dup_a),
        Err(AssetLayerError::DuplicateLayerId { .. })
    ));

    // Invalid prefix
    let bad_prefix = root.join("bad_prefix");
    write_file(
        &bad_prefix.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "bad_prefix",
            "kind": "game",
            "mounts": [{"prefix": "bad/prefix", "dir": "assets"}]
        }"#,
    );
    assert!(matches!(
        AssetLayerStack::discover(&bad_prefix),
        Err(AssetLayerError::Invalid { .. })
    ));

    // Engine -> Game parent order forbidden
    let eng = root.join("eng_child");
    let game = root.join("game_parent");
    write_file(
        &eng.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "eng_child",
            "kind": "engine",
            "mounts": [{"prefix": "assets", "dir": "assets"}],
            "parents": ["../game_parent"]
        }"#,
    );
    write_file(
        &game.join("asset_layer.json"),
        r#"{
            "schema_version": 1,
            "layer_id": "game_parent",
            "kind": "game",
            "mounts": [{"prefix": "assets", "dir": "assets"}]
        }"#,
    );
    assert!(matches!(
        AssetLayerStack::discover(&eng),
        Err(AssetLayerError::KindOrder { .. })
    ));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn engine_repo_manifest_discovers_default_unit_cube() {
    let engine_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let stack = AssetLayerStack::discover(&engine_root).unwrap();
    assert_eq!(stack.layer_ids(), vec!["ubuntunux-engine"]);
    let (layer, abs) = stack
        .resolve("assets/meshes/engine/unit_cube.gltf")
        .unwrap();
    assert_eq!(layer, "ubuntunux-engine");
    assert!(abs.is_file());
}
