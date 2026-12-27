use anyhow::{Context, Result};
use clap::Subcommand;
use core_schema::{AssetManifest, CacheCompression, SignedAssetManifest};
use engine_pipeline::asset_db::{
    AssetDb, AssetSigningKeypair, ManifestHistoryStore, ScanConfig, scan_directory, sign_manifest,
};
use engine_runtime::PakBuilder;
use serde::Serialize;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum AssetDbCommand {
    /// Scan a directory read-only into a canonical BLAKE3 asset manifest.
    Scan {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        out_manifest: Option<PathBuf>,
        #[arg(long)]
        sign_seed_hex: Option<String>,
        #[arg(long)]
        root_label: Option<String>,
        #[arg(long)]
        fast: bool,
    },
    /// Compute dry-run multi-hop reverse-DAG impact report for target asset paths.
    Impact {
        #[arg(long)]
        manifest: PathBuf,
        /// Comma-separated normalized logical paths.
        #[arg(long)]
        targets: String,
    },
    /// Commit, list, or atomically roll back asset manifest revisions.
    Rollback {
        #[arg(long)]
        history_dir: PathBuf,
        #[arg(long)]
        list: bool,
        #[arg(long)]
        to_revision: Option<u64>,
        #[arg(long)]
        commit_manifest: Option<PathBuf>,
    },
    /// Pack a directory into a deterministic Ed25519-signed `UBPK` archive.
    PackPak {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        out_pak: PathBuf,
        #[arg(long, default_value = "lz4")]
        compression: String,
        #[arg(long)]
        sign_seed_hex: Option<String>,
    },
}

#[derive(Debug, Serialize)]
struct ScanSummary {
    root: String,
    elapsed_ms: f64,
    entry_count: usize,
    total_size_bytes: u64,
    total_vram_bytes: u64,
    broken_reference_count: usize,
    signed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    signer_public_key_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    written_manifest: Option<String>,
}

#[derive(Debug, Serialize)]
struct PackPakSummary {
    root: String,
    out_pak: String,
    compression: String,
    entry_count: usize,
    pak_size_bytes: u64,
    signer_public_key_hex: String,
}

#[allow(clippy::disallowed_methods)]
fn now() -> std::time::Instant {
    std::time::Instant::now()
}

pub fn run_asset_db(cmd: AssetDbCommand) -> Result<()> {
    match cmd {
        AssetDbCommand::Scan {
            root,
            out_manifest,
            sign_seed_hex,
            root_label,
            fast,
        } => {
            let label = root_label.unwrap_or_else(|| {
                root.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("assets")
                    .to_owned()
            });
            let cfg = ScanConfig {
                root_label: label,
                compute_content_hash: !fast,
                ..ScanConfig::new("assets")
            };
            let start = now();
            let manifest = scan_directory(&root, &cfg)?;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let total_size_bytes: u64 = manifest.entries.values().map(|e| e.size_bytes).sum();
            let total_vram_bytes: u64 = manifest
                .entries
                .values()
                .map(|e| e.metrics.vram_bytes)
                .sum();
            let db = AssetDb::from_manifest(manifest.clone());
            let broken_reference_count = db.validate_references().len();

            let (signed_opt, signer_pk_hex) = if let Some(seed_hex) = sign_seed_hex {
                let kp = AssetSigningKeypair::from_seed_hex(&seed_hex)?;
                let signed = sign_manifest(&manifest, &kp)?;
                let pk = signed.signer_public_key_hex.clone();
                (Some(signed), Some(pk))
            } else {
                (None, None)
            };

            let written_manifest = if let Some(out) = out_manifest {
                if let Some(parent) = out.parent() {
                    fs::create_dir_all(parent)?;
                }
                let json = if let Some(signed) = &signed_opt {
                    serde_json::to_vec_pretty(signed)?
                } else {
                    serde_json::to_vec_pretty(&manifest)?
                };
                fs::write(&out, json)?;
                Some(out.display().to_string())
            } else {
                None
            };

            let summary = ScanSummary {
                root: root.display().to_string(),
                elapsed_ms,
                entry_count: manifest.entries.len(),
                total_size_bytes,
                total_vram_bytes,
                broken_reference_count,
                signed: signed_opt.is_some(),
                signer_public_key_hex: signer_pk_hex,
                written_manifest,
            };
            println!("{}", serde_json::to_string_pretty(&summary)?);
            Ok(())
        }
        AssetDbCommand::Impact { manifest, targets } => {
            let loaded = load_manifest_file(&manifest)?;
            let db = AssetDb::from_manifest(loaded);
            let target_list: Vec<String> = targets
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let report = db.impact_dry_run(&target_list);
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        AssetDbCommand::Rollback {
            history_dir,
            list,
            to_revision,
            commit_manifest,
        } => {
            let store = ManifestHistoryStore::open(&history_dir);
            if let Some(path) = commit_manifest {
                let loaded = load_manifest_file(&path)?;
                let rec = store.commit(&loaded)?;
                println!("{}", serde_json::to_string_pretty(&rec)?);
            } else if let Some(rev) = to_revision {
                let restored = store.rollback_to(rev)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "restored_revision": restored.manifest_revision,
                        "entry_count": restored.entries.len(),
                    }))?
                );
            } else {
                let _ = list;
                let records = store.list_revisions()?;
                println!("{}", serde_json::to_string_pretty(&records)?);
            }
            Ok(())
        }
        AssetDbCommand::PackPak {
            root,
            out_pak,
            compression,
            sign_seed_hex,
        } => {
            let codec = match compression.to_ascii_lowercase().as_str() {
                "none" => CacheCompression::None,
                "lz4" => CacheCompression::Lz4,
                "zstd" => CacheCompression::Zstd,
                other => anyhow::bail!("unsupported compression '{other}' (use none|lz4|zstd)"),
            };
            let manifest = scan_directory(&root, &ScanConfig::new("pak_bundle"))?;
            let kp = match sign_seed_hex {
                Some(hex) => AssetSigningKeypair::from_seed_hex(&hex)?,
                None => AssetSigningKeypair::from_seed_bytes([0u8; 32]),
            };
            let signed = sign_manifest(&manifest, &kp)?;
            let pak_size_bytes = PakBuilder::build_from_dir(&root, &signed, codec, &out_pak)?;
            let summary = PackPakSummary {
                root: root.display().to_string(),
                out_pak: out_pak.display().to_string(),
                compression,
                entry_count: manifest.entries.len(),
                pak_size_bytes,
                signer_public_key_hex: signed.signer_public_key_hex,
            };
            println!("{}", serde_json::to_string_pretty(&summary)?);
            Ok(())
        }
    }
}

fn load_manifest_file(path: &PathBuf) -> Result<AssetManifest> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read manifest {}", path.display()))?;
    if let Ok(signed) = serde_json::from_str::<SignedAssetManifest>(&raw) {
        return Ok(signed.manifest);
    }
    serde_json::from_str::<AssetManifest>(&raw)
        .with_context(|| format!("failed to parse manifest JSON {}", path.display()))
}
