//! Zero-Step `BLAKE3`-deduplicated file watcher triggering live hot-reload events
//! within ~50-200ms of saving `.dds`, `.spirv`, `.data`, `.json`, `.bank`, or `.slang` files.

use crate::bridge::HotReloadBridge;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const WATCHED_EXTENSIONS: &[&str] = &[
    "dds", "png", "spirv", "spv", "slang", "glsl", "comp", "data", "json", "bank", "ogg",
    "matinst", "scene", "model", "gltf", "fx", "hfield", "scenario",
];

/// Background recursive filesystem watcher with content-hash deduplication.
pub struct AutoCookWatcher {
    _watcher: RecommendedWatcher,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl AutoCookWatcher {
    /// Starts watching `roots` recursively and publishing deduplicated edits into `bridge`.
    pub fn start(
        roots: Vec<PathBuf>,
        debounce_ms: u64,
        bridge: HotReloadBridge,
    ) -> Result<Self, notify::Error> {
        let mounts = roots.into_iter().map(|r| (String::new(), r)).collect();
        Self::start_mounted(mounts, debounce_ms, bridge)
    }

    /// Starts watching `(prefix, root)` mount pairs recursively and publishing
    /// prefix-qualified logical paths (`"<prefix>/<rel>"` when prefix is non-empty).
    pub fn start_mounted(
        mounts: Vec<(String, PathBuf)>,
        debounce_ms: u64,
        bridge: HotReloadBridge,
    ) -> Result<Self, notify::Error> {
        let (raw_tx, raw_rx) = crossbeam_channel::unbounded::<PathBuf>();
        let canonical_mounts: Vec<(String, PathBuf)> = mounts
            .iter()
            .filter_map(|(prefix, p)| {
                let canon = p.canonicalize().ok()?;
                let clean = prefix.replace('\\', "/").trim_matches('/').to_owned();
                Some((clean, canon))
            })
            .collect();

        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            let Ok(event) = res else {
                return;
            };
            if matches!(
                event.kind,
                EventKind::Modify(_) | EventKind::Create(_) | EventKind::Any
            ) {
                for p in event.paths {
                    let _ = raw_tx.send(p);
                }
            }
        })?;

        for (_, root) in &mounts {
            if root.exists() {
                watcher.watch(root, RecursiveMode::Recursive)?;
            }
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let debounce = Duration::from_millis(debounce_ms.max(15));

        let worker = thread::spawn(move || {
            let mut hashes: BTreeMap<PathBuf, String> = BTreeMap::new();
            let mut pending: BTreeMap<PathBuf, std::time::Instant> = BTreeMap::new();
            loop {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                while let Ok(p) = raw_rx.try_recv() {
                    if is_watched_file(&p) {
                        pending.insert(p, monotonic_now());
                    }
                }
                let now = monotonic_now();
                let ready: Vec<PathBuf> = pending
                    .iter()
                    .filter(|(_, ts)| now.duration_since(**ts) >= debounce)
                    .map(|(p, _)| p.clone())
                    .collect();

                for path in ready {
                    pending.remove(&path);
                    let Ok(bytes) = fs::read(&path) else {
                        continue;
                    };
                    let digest = blake3::hash(&bytes).to_hex().to_string();
                    if hashes.get(&path).map(String::as_str) == Some(digest.as_str()) {
                        continue;
                    }
                    hashes.insert(path.clone(), digest.clone());
                    let ext = path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let logical = mounted_logical_path(&path, &canonical_mounts);
                    bridge.publish(logical, ext, digest, path.display().to_string());
                }
                thread::sleep(Duration::from_millis(10));
            }
        });

        Ok(Self {
            _watcher: watcher,
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for AutoCookWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::disallowed_methods)]
fn monotonic_now() -> std::time::Instant {
    std::time::Instant::now()
}

fn is_watched_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    WATCHED_EXTENSIONS.contains(&lower.as_str())
}

/// Maps a filesystem path to its logical relative path using the first matching mount.
/// Empty prefixes produce `<rel>`; non-empty prefixes produce `<prefix>/<rel>`.
pub fn mounted_logical_path(path: &Path, mounts: &[(String, PathBuf)]) -> String {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    for (prefix, root) in mounts {
        if let Ok(rel) = canon.strip_prefix(root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if prefix.is_empty() {
                return rel_str;
            }
            return format!("{prefix}/{rel_str}");
        }
    }
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_logical_path_prepends_prefix_when_non_empty() {
        let tmp =
            std::env::temp_dir().join(format!("ubuntunux_watch_mount_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let assets = tmp.join("assets/textures");
        fs::create_dir_all(&assets).unwrap();
        let file = assets.join("hero.dds");
        fs::write(&file, b"dds").unwrap();

        let canon_assets = tmp.join("assets").canonicalize().unwrap();
        let with_prefix = vec![("assets".to_owned(), canon_assets.clone())];
        assert_eq!(
            mounted_logical_path(&file, &with_prefix),
            "assets/textures/hero.dds"
        );

        let no_prefix = vec![(String::new(), canon_assets)];
        assert_eq!(mounted_logical_path(&file, &no_prefix), "textures/hero.dds");

        let _ = fs::remove_dir_all(&tmp);
    }
}
