use core_schema::{AssetIoError, VirtualAssetIo, normalize_logical_path};
use std::fs;
use std::path::{Path, PathBuf};

/// Read-only local filesystem implementation of [`VirtualAssetIo`] (`ADR-007`).
///
/// Enforces logical path normalization and canonical prefix checks so asset loads
/// cannot escape mounted root directories.
#[derive(Clone, Debug, Default)]
pub struct LocalFsProvider {
    roots: Vec<PathBuf>,
    mounts: Vec<(String, PathBuf)>,
}

impl LocalFsProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_root(&mut self, root: impl Into<PathBuf>) {
        let p = root.into();
        let canonical = p.canonicalize().unwrap_or(p);
        self.roots.push(canonical);
    }

    pub fn add_mount(&mut self, prefix: impl Into<String>, root: impl Into<PathBuf>) {
        let raw_prefix = prefix.into();
        let clean = raw_prefix.replace('\\', "/").trim_matches('/').to_owned();
        if clean.is_empty() {
            self.add_root(root);
            return;
        }
        let p = root.into();
        let canonical = p.canonicalize().unwrap_or(p);
        self.mounts.push((clean, canonical));
    }

    fn resolve_within(
        base: &Path,
        rel: &str,
        logical_path: &str,
    ) -> Result<Option<PathBuf>, AssetIoError> {
        let candidate = base.join(rel);
        if !candidate.is_file() {
            return Ok(None);
        }
        let canonical = candidate
            .canonicalize()
            .map_err(|err| AssetIoError::IoFailure {
                path: logical_path.to_owned(),
                detail: err.to_string(),
            })?;
        if !canonical.starts_with(base) {
            return Err(AssetIoError::InvalidLogicalPath {
                path: logical_path.to_owned(),
                reason: "resolved path escapes mounted root directory".to_owned(),
            });
        }
        Ok(Some(canonical))
    }

    fn resolve(&self, normalized: &str) -> Result<Option<PathBuf>, AssetIoError> {
        for (prefix, root) in &self.mounts {
            if let Some(rest) = normalized
                .strip_prefix(prefix)
                .and_then(|s| s.strip_prefix('/'))
                && let Some(found) = Self::resolve_within(root, rest, normalized)?
            {
                return Ok(Some(found));
            }
        }
        for root in &self.roots {
            if let Some(found) = Self::resolve_within(root, normalized, normalized)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
}

impl VirtualAssetIo for LocalFsProvider {
    fn read_bytes(&self, logical_path: &str) -> Result<Vec<u8>, AssetIoError> {
        let normalized = normalize_logical_path(logical_path)?;
        let Some(full_path) = self.resolve(&normalized)? else {
            return Err(AssetIoError::NotFound { path: normalized });
        };
        fs::read(&full_path).map_err(|err| AssetIoError::IoFailure {
            path: normalized,
            detail: err.to_string(),
        })
    }

    fn exists(&self, logical_path: &str) -> bool {
        let Ok(normalized) = normalize_logical_path(logical_path) else {
            return false;
        };
        matches!(self.resolve(&normalized), Ok(Some(_)))
    }
}
