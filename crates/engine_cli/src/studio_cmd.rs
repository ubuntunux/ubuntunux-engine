use anyhow::{Context, Result};
use core_ids::AssetGuid;
use core_schema::{AssetManifest, TuningParamDescriptor, TuningStore};
use engine_pipeline::asset_db::{AssetDb, ScanConfig, scan_directory};
use engine_runtime::{
    HotReloadBridge, StudioCurve, StudioCurvePoint, StudioPreset, StudioServer,
    StudioStateSnapshot, StudioWsMessage, read_ws_frame, write_ws_frame, ws_client_connect,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::io::BufReader;
use std::path::PathBuf;
use std::time::Duration;

pub fn studio_template_html() -> Result<String> {
    let local = PathBuf::from("ubuntunux-engine/studio_web/index.html");
    let path = if local.is_file() {
        local
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../studio_web/index.html")
    };
    fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))
}

#[allow(clippy::too_many_arguments)]
pub fn run_studio_cmd(
    project_root: PathBuf,
    out_html: PathBuf,
    balance_json: Option<PathBuf>,
    perf_json: Option<PathBuf>,
    serve: bool,
    port: u16,
    self_test: bool,
) -> Result<()> {
    let mut merged = AssetManifest {
        root_label: project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project")
            .to_owned(),
        ..AssetManifest::default()
    };
    let has_campaign_catalog = project_root
        .join("game_data/campaign_catalog.json")
        .is_file();
    for sub in ["assets", "game_data"] {
        let dir = project_root.join(sub);
        if !dir.is_dir() {
            continue;
        }
        let sub_m = scan_directory(&dir, &ScanConfig::new(sub))?;
        for (rel, mut entry) in sub_m.entries {
            if sub == "game_data" && rel == "combat_catalog.json" && has_campaign_catalog {
                continue;
            }
            let prefixed = format!("{sub}/{rel}");
            entry.logical_path = prefixed.clone();
            entry.guid = AssetGuid::from_logical_path(&prefixed);
            for dep in &mut entry.dependencies {
                if !dep.starts_with("assets/") && !dep.starts_with("game_data/") {
                    *dep = format!("{sub}/{dep}");
                }
            }
            merged.entries.insert(prefixed, entry);
        }
    }
    let db = AssetDb::from_manifest(merged.clone());
    let broken_refs = db.validate_references();
    let total_bytes: u64 = merged.entries.values().map(|e| e.size_bytes).sum();
    let atlas_summary = json!({
        "total_assets": merged.entries.len(),
        "broken_references": broken_refs.len(),
        "total_bytes": total_bytes,
    });

    let balance_val = match balance_json {
        Some(path) => serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&path)?)?,
        None => serde_json::json!({}),
    };
    let perf_val = match perf_json {
        Some(path) => serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&path)?)?,
        None => serde_json::json!({}),
    };

    let descriptors = vec![
        TuningParamDescriptor {
            group: "combat".to_owned(),
            key: "enemy_damage_mult".to_owned(),
            default_value: json!(1.0),
            min_value: Some(0.4),
            max_value: Some(2.5),
            description: "Global incoming damage multiplier for combat encounters.".to_owned(),
        },
        TuningParamDescriptor {
            group: "economy".to_owned(),
            key: "scarcity_slope".to_owned(),
            default_value: json!(0.18),
            min_value: Some(0.02),
            max_value: Some(0.8),
            description: "Supply/demand elasticity for dynamic market pricing.".to_owned(),
        },
        TuningParamDescriptor {
            group: "ai".to_owned(),
            key: "aggression_bias".to_owned(),
            default_value: json!(0.55),
            min_value: Some(0.1),
            max_value: Some(1.0),
            description: "Bias toward offensive/delve utility scoring.".to_owned(),
        },
    ];
    let mut tuning = TuningStore::new();
    for d in &descriptors {
        tuning.set(d.group.clone(), d.key.clone(), d.default_value.clone());
    }

    let mut std_vals = BTreeMap::new();
    std_vals
        .entry("combat".to_owned())
        .or_insert_with(BTreeMap::new)
        .insert("enemy_damage_mult".to_owned(), json!(1.0));
    std_vals
        .entry("economy".to_owned())
        .or_insert_with(BTreeMap::new)
        .insert("scarcity_slope".to_owned(), json!(0.18));
    let mut intense_vals = BTreeMap::new();
    intense_vals
        .entry("combat".to_owned())
        .or_insert_with(BTreeMap::new)
        .insert("enemy_damage_mult".to_owned(), json!(1.65));
    intense_vals
        .entry("economy".to_owned())
        .or_insert_with(BTreeMap::new)
        .insert("scarcity_slope".to_owned(), json!(0.48));

    let state = StudioStateSnapshot {
        title: format!(
            "ubuntunux-engine · Studio ({})",
            project_root
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("project")
        ),
        generation: tuning.generation(),
        descriptors,
        tuning,
        curves: vec![
            StudioCurve {
                id: "ai_utility_aggression".to_owned(),
                label: "AI Utility Aggression".to_owned(),
                points: vec![
                    StudioCurvePoint { x: 0.0, y: 0.25 },
                    StudioCurvePoint { x: 0.5, y: 0.72 },
                    StudioCurvePoint { x: 1.0, y: 1.35 },
                ],
            },
            StudioCurve {
                id: "economy_scarcity_curve".to_owned(),
                label: "Economy Scarcity Multiplier".to_owned(),
                points: vec![
                    StudioCurvePoint { x: 0.0, y: 1.8 },
                    StudioCurvePoint { x: 0.5, y: 1.0 },
                    StudioCurvePoint { x: 1.0, y: 0.65 },
                ],
            },
        ],
        presets: vec![
            StudioPreset {
                id: "preset_a_standard".to_owned(),
                label: "Preset A · Standard".to_owned(),
                description: "Baseline campaign & economy tuning.".to_owned(),
                values: std_vals,
            },
            StudioPreset {
                id: "preset_b_intense".to_owned(),
                label: "Preset B · Intense".to_owned(),
                description: "Higher enemy lethality and sharper scarcity pricing.".to_owned(),
                values: intense_vals,
            },
        ],
        active_preset: "preset_a_standard".to_owned(),
        reports: json!({
            "atlas_summary": atlas_summary,
            "balance": balance_val,
            "perf": perf_val,
        }),
    };

    let template = studio_template_html()?;
    let injected = serde_json::to_string(&state)?;
    let html = template.replace("__STUDIO_INITIAL_STATE__", &injected);
    if let Some(parent) = out_html.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&out_html, &html)?;

    let mut self_test_report = serde_json::Value::Null;
    if self_test {
        let bridge = HotReloadBridge::new();
        let server =
            StudioServer::bind("127.0.0.1:0", state.clone(), html.clone(), bridge.clone())?;
        let mut ws = ws_client_connect(server.local_addr(), "/ws")?;
        let mut reader = BufReader::new(ws.try_clone()?);
        let init_frame = read_ws_frame(&mut reader)?.context("missing initial ws snapshot")?;
        let _: StudioWsMessage = serde_json::from_slice(&init_frame.payload)?;

        for msg in [
            StudioWsMessage::SetParam {
                group: "combat".to_owned(),
                key: "enemy_damage_mult".to_owned(),
                value: json!(1.25),
            },
            StudioWsMessage::UpdateCurve {
                id: "ai_utility_aggression".to_owned(),
                points: vec![
                    StudioCurvePoint { x: 0.0, y: 0.3 },
                    StudioCurvePoint { x: 1.0, y: 1.6 },
                ],
            },
            StudioWsMessage::ApplyPreset {
                preset_id: "preset_b_intense".to_owned(),
            },
        ] {
            write_ws_frame(&mut ws, 0x1, &serde_json::to_vec(&msg)?, true)?;
            let reply_frame = read_ws_frame(&mut reader)?.context("missing ws reply")?;
            let reply: StudioWsMessage = serde_json::from_slice(&reply_frame.payload)?;
            if matches!(reply, StudioWsMessage::Error { .. }) {
                anyhow::bail!("studio ws self-test error: {reply:?}");
            }
        }
        let events = bridge.drain_events();
        let final_state = server.state_snapshot();
        self_test_report = json!({
            "ws_roundtrip_ok": events.len() == 3,
            "hot_reload_events": events.len(),
            "active_preset": final_state.active_preset,
            "final_generation": final_state.generation,
        });
    }

    let summary = json!({
        "out_html": out_html.display().to_string(),
        "html_bytes": html.len(),
        "total_assets": merged.entries.len(),
        "broken_references": broken_refs.len(),
        "self_test": self_test_report,
    });
    println!("{}", serde_json::to_string_pretty(&summary)?);

    if serve {
        let bridge = HotReloadBridge::new();
        let server = StudioServer::bind(&format!("127.0.0.1:{port}"), state, html, bridge)?;
        eprintln!("StudioServer listening at http://{}", server.local_addr());
        loop {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    Ok(())
}
