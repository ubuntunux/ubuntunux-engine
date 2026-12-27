use anyhow::{Context, Result};
use core_schema::BrokenReference;
use engine_pipeline::asset_db::{
    AssetDb, AssetOverride, LayeredScanReport, LayeredScanRequest, ScanConfig, scan_layered_mounts,
};
use engine_runtime::AssetLayerStack;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
struct MountInfoDto {
    prefix: String,
    dir: String,
    exists: bool,
}

#[derive(Debug, Serialize)]
struct LayerInfoDto {
    layer_id: String,
    kind: String,
    root: String,
    mounts: Vec<MountInfoDto>,
}

#[derive(Debug, Serialize)]
struct ResolveResultDto {
    logical_path: String,
    layer_id: Option<String>,
    absolute_path: Option<String>,
}

#[derive(Debug, Serialize)]
struct AssetLayersReport {
    project_root: String,
    layers: Vec<LayerInfoDto>,
    known_prefixes: Vec<String>,
    scanned_prefixes: Vec<String>,
    entry_count: usize,
    layer_entry_counts: BTreeMap<String, usize>,
    overrides: Vec<AssetOverride>,
    unexpected_override_count: usize,
    broken_reference_count: usize,
    broken_references: Vec<BrokenReference>,
    resolved: Vec<ResolveResultDto>,
}

/// Scans `project_root` using `asset_layer.json` when present, or a legacy synthetic layer.
pub(crate) fn scan_project_layers(
    project_root: &Path,
    prefixes: &[&str],
) -> Result<(AssetLayerStack, LayeredScanReport)> {
    let stack = AssetLayerStack::discover_or_legacy(project_root, prefixes).with_context(|| {
        format!(
            "failed to resolve asset layers at {}",
            project_root.display()
        )
    })?;
    let mounts = stack.mounts_for_prefixes(prefixes);
    let label = project_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project");
    let cfg = ScanConfig {
        compute_content_hash: false,
        ..ScanConfig::new(label)
    };
    let report = scan_layered_mounts(
        &LayeredScanRequest {
            mounts: &mounts,
            known_prefixes: stack.known_prefixes(),
            allowed_overrides: stack.allowed_overrides(),
        },
        &cfg,
    )?;
    Ok((stack, report))
}

pub fn run_asset_layers(
    project_root: PathBuf,
    prefixes: Vec<String>,
    resolve_paths: Vec<String>,
    out_json: Option<PathBuf>,
    strict: bool,
) -> Result<()> {
    let stack = AssetLayerStack::discover(&project_root).with_context(|| {
        format!(
            "failed to discover asset_layer.json at {}",
            project_root.display()
        )
    })?;
    let effective_prefixes: Vec<String> = if prefixes.is_empty() {
        vec!["assets".to_owned()]
    } else {
        prefixes
    };
    let prefix_refs: Vec<&str> = effective_prefixes.iter().map(String::as_str).collect();
    let mounts = stack.mounts_for_prefixes(&prefix_refs);
    let label = project_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project");
    let cfg = ScanConfig {
        compute_content_hash: false,
        ..ScanConfig::new(label)
    };
    let scan = scan_layered_mounts(
        &LayeredScanRequest {
            mounts: &mounts,
            known_prefixes: stack.known_prefixes(),
            allowed_overrides: stack.allowed_overrides(),
        },
        &cfg,
    )?;

    let db = AssetDb::from_manifest(scan.manifest.clone());
    let broken = db.validate_references();
    let unexpected_override_count = scan.unexpected_overrides().len();

    let resolved: Vec<ResolveResultDto> = resolve_paths
        .iter()
        .map(|logical| match stack.resolve(logical) {
            Some((layer_id, abs)) => ResolveResultDto {
                logical_path: logical.clone(),
                layer_id: Some(layer_id),
                absolute_path: Some(abs.display().to_string()),
            },
            None => ResolveResultDto {
                logical_path: logical.clone(),
                layer_id: None,
                absolute_path: None,
            },
        })
        .collect();
    let unresolved_count = resolved.iter().filter(|r| r.layer_id.is_none()).count();

    let layers: Vec<LayerInfoDto> = stack
        .layers()
        .iter()
        .map(|layer| {
            let layer_mounts = layer
                .manifest
                .mounts
                .iter()
                .map(|m| {
                    let dir = layer.root.join(&m.dir);
                    let exists = dir.is_dir();
                    let display_dir = if exists {
                        dir.canonicalize().unwrap_or(dir)
                    } else {
                        dir
                    };
                    MountInfoDto {
                        prefix: m.prefix.clone(),
                        dir: display_dir.display().to_string(),
                        exists,
                    }
                })
                .collect();
            LayerInfoDto {
                layer_id: layer.manifest.layer_id.clone(),
                kind: layer.manifest.kind.as_str().to_owned(),
                root: layer.root.display().to_string(),
                mounts: layer_mounts,
            }
        })
        .collect();

    let report = AssetLayersReport {
        project_root: project_root
            .canonicalize()
            .unwrap_or_else(|_| project_root.clone())
            .display()
            .to_string(),
        layers,
        known_prefixes: stack.known_prefixes().into_iter().collect(),
        scanned_prefixes: effective_prefixes,
        entry_count: scan.manifest.entries.len(),
        layer_entry_counts: scan.layer_entry_counts,
        overrides: scan.overrides,
        unexpected_override_count,
        broken_reference_count: broken.len(),
        broken_references: broken.into_iter().take(20).collect(),
        resolved,
    };

    let pretty = serde_json::to_string_pretty(&report)?;
    if let Some(path) = out_json {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, format!("{pretty}\n"))?;
    }
    println!("{pretty}");

    if strict
        && (report.broken_reference_count > 0
            || report.unexpected_override_count > 0
            || unresolved_count > 0)
    {
        anyhow::bail!(
            "asset-layers --strict failed: broken_references={}, unexpected_overrides={}, unresolved_paths={}",
            report.broken_reference_count,
            report.unexpected_override_count,
            unresolved_count
        );
    }
    Ok(())
}
