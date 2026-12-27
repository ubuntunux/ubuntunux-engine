use super::LocalFsProvider;
use core_schema::{
    ASSET_LAYER_FILE_NAME, AssetLayerError, AssetLayerKind, AssetLayerManifest, AssetLayerMount,
    ResolvedLayerMount, normalize_logical_path,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_LAYER_DEPTH: usize = 8;

/// A single validated asset layer paired with its canonical root directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedAssetLayer {
    pub manifest: AssetLayerManifest,
    pub root: PathBuf,
}

/// Priority-ordered stack of asset layers (`index 0` wins over parents) (`ADR-012`).
///
/// Replaces StoneAge-style file copying with deterministic layered mount resolution:
/// game layers override parent engine layers without mutating engine directories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetLayerStack {
    layers: Vec<ResolvedAssetLayer>,
    legacy: bool,
}

impl AssetLayerStack {
    /// Loads and validates the layer stack rooted at `project_root/asset_layer.json`.
    pub fn discover(project_root: &Path) -> Result<Self, AssetLayerError> {
        let mut active = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut seen_ids = BTreeSet::new();
        let mut layers = Vec::new();
        Self::load_dfs(
            project_root,
            0,
            None,
            &mut active,
            &mut visited,
            &mut seen_ids,
            &mut layers,
        )?;
        Ok(Self {
            layers,
            legacy: false,
        })
    }

    fn load_dfs(
        raw_root: &Path,
        depth: usize,
        child_ctx: Option<(&str, AssetLayerKind)>,
        active: &mut BTreeSet<PathBuf>,
        visited: &mut BTreeSet<PathBuf>,
        seen_ids: &mut BTreeSet<String>,
        out: &mut Vec<ResolvedAssetLayer>,
    ) -> Result<(), AssetLayerError> {
        if depth > MAX_LAYER_DEPTH {
            return Err(AssetLayerError::DepthExceeded {
                max_depth: MAX_LAYER_DEPTH,
            });
        }
        let manifest_path = raw_root.join(ASSET_LAYER_FILE_NAME);
        if !manifest_path.is_file() {
            return Err(AssetLayerError::NotFound {
                path: manifest_path.display().to_string(),
            });
        }
        let canonical_root = raw_root.canonicalize().map_err(|err| AssetLayerError::Io {
            path: raw_root.display().to_string(),
            detail: err.to_string(),
        })?;
        if active.contains(&canonical_root) {
            return Err(AssetLayerError::Cycle {
                path: canonical_root.display().to_string(),
            });
        }
        if visited.contains(&canonical_root) {
            return Ok(());
        }

        let canonical_manifest = canonical_root.join(ASSET_LAYER_FILE_NAME);
        let text = fs::read_to_string(&canonical_manifest).map_err(|err| AssetLayerError::Io {
            path: canonical_manifest.display().to_string(),
            detail: err.to_string(),
        })?;
        let manifest: AssetLayerManifest =
            serde_json::from_str(&text).map_err(|err| AssetLayerError::Parse {
                path: canonical_manifest.display().to_string(),
                detail: err.to_string(),
            })?;
        manifest.validate()?;

        if let Some((child_id, child_kind)) = child_ctx
            && child_kind == AssetLayerKind::Engine
            && manifest.kind == AssetLayerKind::Game
        {
            return Err(AssetLayerError::KindOrder {
                child: child_id.to_owned(),
                parent: manifest.layer_id.clone(),
            });
        }

        if !seen_ids.insert(manifest.layer_id.clone()) {
            return Err(AssetLayerError::DuplicateLayerId {
                layer_id: manifest.layer_id,
            });
        }

        active.insert(canonical_root.clone());
        let parents = manifest.parents.clone();
        let layer_id = manifest.layer_id.clone();
        let layer_kind = manifest.kind;
        out.push(ResolvedAssetLayer {
            manifest,
            root: canonical_root.clone(),
        });

        for parent_rel in &parents {
            let parent_root = canonical_root.join(parent_rel);
            Self::load_dfs(
                &parent_root,
                depth + 1,
                Some((&layer_id, layer_kind)),
                active,
                visited,
                seen_ids,
                out,
            )?;
        }

        active.remove(&canonical_root);
        visited.insert(canonical_root);
        Ok(())
    }

    /// Walks upward from `start` looking for the first directory containing `asset_layer.json`.
    pub fn discover_upward(start: &Path) -> Result<Option<Self>, AssetLayerError> {
        let base = if start.is_file() {
            start.parent().unwrap_or(start)
        } else {
            start
        };
        let canonical = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
        for ancestor in canonical.ancestors() {
            if ancestor.join(ASSET_LAYER_FILE_NAME).is_file() {
                return Self::discover(ancestor).map(Some);
            }
        }
        Ok(None)
    }

    /// Loads `asset_layer.json` at `root` when present, or synthesizes a single legacy layer
    /// mounting each prefix in `legacy_prefixes` to `root/<prefix>`.
    pub fn discover_or_legacy(
        root: &Path,
        legacy_prefixes: &[&str],
    ) -> Result<Self, AssetLayerError> {
        if root.join(ASSET_LAYER_FILE_NAME).is_file() {
            return Self::discover(root);
        }
        let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let mounts = legacy_prefixes
            .iter()
            .map(|p| AssetLayerMount {
                prefix: (*p).to_owned(),
                dir: (*p).to_owned(),
            })
            .collect();
        let manifest = AssetLayerManifest {
            schema_version: core_schema::ASSET_LAYER_SCHEMA_VERSION,
            layer_id: "legacy_root".to_owned(),
            kind: AssetLayerKind::Game,
            mounts,
            source_dir: None,
            parents: Vec::new(),
            allowed_overrides: Vec::new(),
        };
        Ok(Self {
            layers: vec![ResolvedAssetLayer {
                manifest,
                root: canonical_root,
            }],
            legacy: true,
        })
    }

    pub fn layers(&self) -> &[ResolvedAssetLayer] {
        &self.layers
    }

    pub fn layer_ids(&self) -> Vec<&str> {
        self.layers
            .iter()
            .map(|l| l.manifest.layer_id.as_str())
            .collect()
    }

    pub fn is_legacy(&self) -> bool {
        self.legacy
    }

    /// Returns all mounts across the stack in priority order (`child` before `parent`).
    pub fn mounts(&self) -> Vec<ResolvedLayerMount> {
        let mut out = Vec::new();
        for layer in &self.layers {
            for mount in &layer.manifest.mounts {
                let raw_dir = layer.root.join(&mount.dir);
                let exists = raw_dir.is_dir();
                let dir = if exists {
                    raw_dir.canonicalize().unwrap_or(raw_dir)
                } else {
                    raw_dir
                };
                out.push(ResolvedLayerMount {
                    layer_id: layer.manifest.layer_id.clone(),
                    prefix: mount.prefix.clone(),
                    dir,
                    exists,
                });
            }
        }
        out
    }

    /// Returns mounts filtered to the specified logical prefixes, preserving priority order.
    pub fn mounts_for_prefixes(&self, prefixes: &[&str]) -> Vec<ResolvedLayerMount> {
        self.mounts()
            .into_iter()
            .filter(|m| prefixes.iter().any(|p| *p == m.prefix))
            .collect()
    }

    /// All logical mount prefixes declared anywhere in the stack.
    pub fn known_prefixes(&self) -> BTreeSet<String> {
        if self.legacy {
            let mut set: BTreeSet<String> = self
                .layers
                .iter()
                .flat_map(|l| l.manifest.mounts.iter().map(|m| m.prefix.clone()))
                .collect();
            set.insert("assets".to_owned());
            set.insert("game_data".to_owned());
            return set;
        }
        self.layers
            .iter()
            .flat_map(|l| l.manifest.mounts.iter().map(|m| m.prefix.clone()))
            .collect()
    }

    /// Union of normalized `allowed_overrides` declared across all layers.
    pub fn allowed_overrides(&self) -> BTreeSet<String> {
        self.layers
            .iter()
            .flat_map(|l| l.manifest.allowed_overrides.iter())
            .filter_map(|p| normalize_logical_path(p).ok())
            .collect()
    }

    /// Constructs a [`LocalFsProvider`] mounting existing layer directories in priority order.
    pub fn build_local_fs(&self) -> LocalFsProvider {
        let mut vfs = LocalFsProvider::new();
        for mount in self.mounts() {
            if mount.exists {
                vfs.add_mount(mount.prefix, mount.dir);
            }
        }
        vfs
    }

    /// Resolves a logical path against existing mounts in priority order.
    /// Returns `(winning_layer_id, canonical_absolute_path)`.
    pub fn resolve(&self, logical: &str) -> Option<(String, PathBuf)> {
        let norm = normalize_logical_path(logical).ok()?;
        for mount in self.mounts() {
            if !mount.exists {
                continue;
            }
            if let Some(rest) = norm
                .strip_prefix(&mount.prefix)
                .and_then(|s| s.strip_prefix('/'))
            {
                let candidate = mount.dir.join(rest);
                if candidate.is_file()
                    && let Ok(canon) = candidate.canonicalize()
                    && canon.starts_with(&mount.dir)
                {
                    return Some((mount.layer_id, canon));
                }
            }
        }
        None
    }

    /// Maps an absolute path back to `(layer_id, logical_path)` using priority order.
    pub fn logical_path_for(&self, abs: &Path) -> Option<(String, String)> {
        let canon = abs.canonicalize().unwrap_or_else(|_| abs.to_path_buf());
        for mount in self.mounts() {
            if !mount.exists {
                continue;
            }
            if let Ok(rel) = canon.strip_prefix(&mount.dir) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if rel_str.is_empty() {
                    continue;
                }
                return Some((mount.layer_id, format!("{}/{}", mount.prefix, rel_str)));
            }
        }
        None
    }
}

/// Opens a project [`LocalFsProvider`] backed by the nearest enclosing `asset_layer.json` stack,
/// or falls back to a plain single-root mount at `start` when no manifest is found.
pub fn open_project_vfs(
    start: &Path,
) -> Result<(LocalFsProvider, Option<AssetLayerStack>), AssetLayerError> {
    if let Some(stack) = AssetLayerStack::discover_upward(start)? {
        Ok((stack.build_local_fs(), Some(stack)))
    } else {
        let mut vfs = LocalFsProvider::new();
        vfs.add_root(start);
        Ok((vfs, None))
    }
}
