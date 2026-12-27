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
        let (raw_tx, raw_rx) = crossbeam_channel::unbounded::<PathBuf>();
        let canonical_roots: Vec<PathBuf> =
            roots.iter().filter_map(|p| p.canonicalize().ok()).collect();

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

        for root in &roots {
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
                    let logical = to_logical_rel(&path, &canonical_roots);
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

fn to_logical_rel(path: &Path, roots: &[PathBuf]) -> String {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    for root in roots {
        if let Ok(rel) = canon.strip_prefix(root) {
            return rel.to_string_lossy().replace('\\', "/");
        }
    }
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_owned()
}
