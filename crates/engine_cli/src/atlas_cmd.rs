use anyhow::{Context, Result};
use core_ids::AssetGuid;
use core_schema::AssetManifest;
use engine_pipeline::asset_db::{AssetDb, ScanConfig, scan_directory};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[allow(clippy::too_many_arguments)]
pub fn run_atlas(
    project_root: PathBuf,
    out_html: PathBuf,
    bundle_json: Option<PathBuf>,
    filmstrip_png: Option<PathBuf>,
    filmstrip_json: Option<PathBuf>,
    catalog_file: Option<PathBuf>,
    sim_balance_json: Option<PathBuf>,
    fun_proxy_json: Option<PathBuf>,
    serve: bool,
    port: u16,
) -> Result<()> {
    let mut merged = AssetManifest {
        root_label: project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project")
            .to_owned(),
        ..AssetManifest::default()
    };

    for sub in ["assets", "game_data"] {
        let dir = project_root.join(sub);
        if !dir.is_dir() {
            continue;
        }
        let sub_m = scan_directory(&dir, &ScanConfig::new(sub))?;
        for (rel, mut entry) in sub_m.entries {
            if rel == "combat_catalog.json" && catalog_file.is_some() {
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
    let broken = db.validate_references();

    // Load game_data JSON (prefer explicit catalog_file or campaign_catalog.json).
    let cat_path = catalog_file.unwrap_or_else(|| {
        let camp = project_root.join("game_data/campaign_catalog.json");
        if camp.is_file() {
            camp
        } else {
            project_root.join("game_data/combat_catalog.json")
        }
    });
    let catalog_json: Value = if cat_path.is_file() {
        serde_json::from_str(&fs::read_to_string(&cat_path)?)?
    } else {
        json!({})
    };

    // Collect cooked audio banks (`.bank`) + base64 OGG data URIs for `<audio>` audition.
    let mut audio_banks = Vec::new();
    let audio_dir = project_root.join("assets/audio");
    if audio_dir.is_dir() {
        for entry in fs::read_dir(&audio_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("bank") {
                let mut bank_val: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
                if let Some(ogg_str) = bank_val.get("cooked_ogg_path").and_then(Value::as_str) {
                    let ogg_path = Path::new(ogg_str);
                    let resolved = if ogg_path.is_file() {
                        Some(ogg_path.to_path_buf())
                    } else {
                        let local = audio_dir.join(ogg_path.file_name().unwrap_or_default());
                        local.is_file().then_some(local)
                    };
                    if let Some(p) = resolved {
                        let bytes = fs::read(&p)?;
                        bank_val["audio_ogg_base64"] = Value::String(encode_base64(&bytes));
                    }
                }
                // Attach matching .scd source if found under assets_src/audio.
                let scd_dir = project_root.join("assets_src/audio");
                if scd_dir.is_dir() {
                    let mut scds = Vec::new();
                    for se in fs::read_dir(&scd_dir)? {
                        let sp = se?.path();
                        if sp.extension().and_then(|s| s.to_str()) == Some("scd") {
                            scds.push(json!({
                                "file": sp.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                                "source": fs::read_to_string(&sp).unwrap_or_default()
                            }));
                        }
                    }
                    bank_val["scd_recipes"] = Value::Array(scds);
                }
                audio_banks.push(bank_val);
            }
        }
    }

    // Optional 2D sprite sheet preview.
    let mut sprites = Vec::new();
    let sprite_dir = project_root.join("assets/sprites");
    if sprite_dir.is_dir() {
        for entry in fs::read_dir(&sprite_dir)? {
            let p = entry?.path();
            if p.extension().and_then(|s| s.to_str()) == Some("png") {
                let bytes = fs::read(&p)?;
                let atlas_p = p.with_extension("atlas.json");
                let atlas_meta: Value = if atlas_p.is_file() {
                    serde_json::from_str(&fs::read_to_string(&atlas_p)?).unwrap_or(json!({}))
                } else {
                    json!({})
                };
                sprites.push(json!({
                    "name": p.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                    "png_base64": encode_base64(&bytes),
                    "atlas": atlas_meta
                }));
            }
        }
    }

    // Optional filmstrip artifact embedding.
    let filmstrip = if let Some(png_p) = filmstrip_png
        && png_p.is_file()
    {
        let png_b64 = encode_base64(&fs::read(&png_p)?);
        let meta: Value = filmstrip_json
            .filter(|p| p.is_file())
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(json!({}));
        json!({ "png_base64": png_b64, "meta": meta })
    } else {
        Value::Null
    };

    let sim_balance = sim_balance_json
        .filter(|p| p.is_file())
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or(Value::Null);
    let fun_proxy = fun_proxy_json
        .filter(|p| p.is_file())
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or(Value::Null);

    let bundle = json!({
        "manifest": merged,
        "broken_references": broken,
        "catalog": catalog_json,
        "audio_banks": audio_banks,
        "sprites": sprites,
        "filmstrip": filmstrip,
        "sim_balance": sim_balance,
        "fun_proxy": fun_proxy,
        "diagnostics": []
    });

    let bundle_path = bundle_json.unwrap_or_else(|| out_html.with_extension("bundle.json"));
    if let Some(parent) = bundle_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&bundle_path, serde_json::to_vec_pretty(&bundle)?)?;

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/visualize_data.py");
    let mut cmd = Command::new("python3");
    cmd.arg(&script)
        .arg("--bundle")
        .arg(&bundle_path)
        .arg("--out-html")
        .arg(&out_html);
    if serve {
        cmd.arg("--serve").arg("--port").arg(port.to_string());
    }
    let output = cmd
        .output()
        .with_context(|| format!("failed to run {}", script.display()))?;
    if !output.status.success() {
        anyhow::bail!(
            "visualize_data.py failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let l10n_keys = bundle["catalog"]["localization"]
        .as_object()
        .map(|m| m.len())
        .unwrap_or(0);
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "out_html": out_html.display().to_string(),
            "bundle_json": bundle_path.display().to_string(),
            "asset_count": merged.entries.len(),
            "broken_references": broken.len(),
            "audio_banks": audio_banks.len(),
            "sprite_sheets": sprites.len(),
            "l10n_keys": l10n_keys,
            "has_filmstrip": !bundle["filmstrip"].is_null(),
            "views_generated": 4
        }))?
    );
    Ok(())
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
