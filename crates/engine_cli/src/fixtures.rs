use anyhow::{Context, Result};
use core_ids::AssetGuid;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const TRACKED_EXTENSIONS: &[&str] = &["gltf", "dds", "model", "matinst", "scene", "data", "bank"];
const MAX_SAMPLES_PER_EXT: usize = 5;

#[derive(Debug, Serialize)]
pub struct FixtureSample {
    pub logical_path: String,
    pub guid: String,
}

#[derive(Debug, Serialize)]
pub struct FixtureReport {
    pub resources_dir: String,
    pub read_only: bool,
    pub total_files_scanned: usize,
    pub counts_by_extension: BTreeMap<String, usize>,
    pub samples_by_extension: BTreeMap<String, Vec<FixtureSample>>,
}

/// Strictly read-only recursive scan of an asset fixtures directory.
pub fn inspect_fixtures(resources_dir: &Path) -> Result<FixtureReport> {
    if !resources_dir.is_dir() {
        anyhow::bail!(
            "resources directory does not exist or is not a directory: {}",
            resources_dir.display()
        );
    }

    let mut counts: BTreeMap<String, usize> = TRACKED_EXTENSIONS
        .iter()
        .map(|ext| ((*ext).to_owned(), 0usize))
        .collect();
    let mut samples: BTreeMap<String, Vec<FixtureSample>> = TRACKED_EXTENSIONS
        .iter()
        .map(|ext| ((*ext).to_owned(), Vec::new()))
        .collect();
    let mut total_files = 0usize;

    walk_dir_readonly(
        resources_dir,
        resources_dir,
        &mut total_files,
        &mut counts,
        &mut samples,
    )?;

    Ok(FixtureReport {
        resources_dir: resources_dir.display().to_string(),
        read_only: true,
        total_files_scanned: total_files,
        counts_by_extension: counts,
        samples_by_extension: samples,
    })
}

fn walk_dir_readonly(
    root: &Path,
    dir: &Path,
    total_files: &mut usize,
    counts: &mut BTreeMap<String, usize>,
    samples: &mut BTreeMap<String, Vec<FixtureSample>>,
) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .with_context(|| format!("failed to read directory {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("failed to enumerate entries in {}", dir.display()))?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("failed to inspect file type of {}", path.display()))?;
        if file_type.is_dir() {
            walk_dir_readonly(root, &path, total_files, counts, samples)?;
        } else if file_type.is_file() {
            *total_files += 1;
            let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
                continue;
            };
            let ext_lower = ext.to_ascii_lowercase();
            let Some(count) = counts.get_mut(&ext_lower) else {
                continue;
            };
            *count += 1;
            if let Some(bucket) = samples.get_mut(&ext_lower)
                && bucket.len() < MAX_SAMPLES_PER_EXT
            {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let guid = AssetGuid::from_logical_path(&rel).to_hex();
                bucket.push(FixtureSample {
                    logical_path: rel,
                    guid,
                });
            }
        }
    }
    Ok(())
}
