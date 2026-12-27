use super::local_fs::{atomic_write_file, validate_blake3_hex};
use core_schema::{AssetIoError, CacheCompression, DataOnlyLimits};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const INDEX_FILE: &str = "index.json";

/// Configuration for the `L3` content-addressed disk cache (`ADR-010`).
#[derive(Clone, Debug)]
pub struct L3CacheConfig {
    pub cache_dir: PathBuf,
    pub max_bytes: u64,
    pub compression: CacheCompression,
    pub limits: DataOnlyLimits,
}

impl L3CacheConfig {
    pub fn new(cache_dir: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            max_bytes,
            compression: CacheCompression::Lz4,
            limits: DataOnlyLimits::default(),
        }
    }
}

/// Runtime telemetry snapshot for [`L3DiskCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct L3CacheStats {
    pub entry_count: usize,
    pub total_bytes: u64,
    pub pinned_count: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CacheEntryMeta {
    stored_bytes: u64,
    uncompressed_bytes: u64,
    compression: CacheCompression,
    last_access_seq: u64,
    hit_count: u64,
    pinned: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CacheIndex {
    next_seq: u64,
    entries: BTreeMap<String, CacheEntryMeta>,
}

struct InnerState {
    index: CacheIndex,
    hits: u64,
    misses: u64,
    evictions: u64,
}

/// Crash-safe flat Content-Addressed `L3` disk cache with deterministic LRU/LFU eviction
/// and pin protection (`ADR-010`).
///
/// Stored files are strictly flat `<blake3_hex>.cas` names so directory traversal is impossible.
pub struct L3DiskCache {
    cfg: L3CacheConfig,
    state: Mutex<InnerState>,
}

impl L3DiskCache {
    pub fn open(cfg: L3CacheConfig) -> Result<Self, AssetIoError> {
        fs::create_dir_all(&cfg.cache_dir).map_err(|err| AssetIoError::IoFailure {
            path: cfg.cache_dir.display().to_string(),
            detail: err.to_string(),
        })?;
        let index_path = cfg.cache_dir.join(INDEX_FILE);
        let index = if index_path.is_file() {
            let raw = fs::read(&index_path).map_err(|err| AssetIoError::IoFailure {
                path: index_path.display().to_string(),
                detail: err.to_string(),
            })?;
            serde_json::from_slice(&raw).unwrap_or_default()
        } else {
            CacheIndex::default()
        };

        Ok(Self {
            cfg,
            state: Mutex::new(InnerState {
                index,
                hits: 0,
                misses: 0,
                evictions: 0,
            }),
        })
    }

    pub fn stats(&self) -> L3CacheStats {
        let state = self.state.lock().expect("l3 cache mutex poisoned");
        let total_bytes = state.index.entries.values().map(|e| e.stored_bytes).sum();
        let pinned_count = state.index.entries.values().filter(|e| e.pinned).count();
        L3CacheStats {
            entry_count: state.index.entries.len(),
            total_bytes,
            pinned_count,
            hits: state.hits,
            misses: state.misses,
            evictions: state.evictions,
        }
    }

    /// Pins a BLAKE3 hash so LRU/LFU eviction skips it.
    pub fn pin(&self, blake3_hex: &str) -> Result<(), AssetIoError> {
        validate_blake3_hex(blake3_hex)?;
        let mut state = self.state.lock().expect("l3 cache mutex poisoned");
        if let Some(meta) = state.index.entries.get_mut(blake3_hex) {
            meta.pinned = true;
            self.persist_index(&state.index)?;
        }
        Ok(())
    }

    /// Sets pinned hashes explicitly; unlisted entries become evictable.
    pub fn set_pinned_set(&self, pinned: &BTreeSet<String>) -> Result<(), AssetIoError> {
        let mut state = self.state.lock().expect("l3 cache mutex poisoned");
        for (hash, meta) in &mut state.index.entries {
            meta.pinned = pinned.contains(hash);
        }
        self.persist_index(&state.index)
    }

    /// Reads, decompresses (bounded), and BLAKE3-verifies a cached entry.
    /// Removes corrupted entries automatically and returns `IntegrityMismatch`.
    pub fn get(&self, blake3_hex: &str) -> Result<Option<Vec<u8>>, AssetIoError> {
        validate_blake3_hex(blake3_hex)?;
        let meta = {
            let mut state = self.state.lock().expect("l3 cache mutex poisoned");
            match state.index.entries.get(blake3_hex).cloned() {
                Some(m) => m,
                None => {
                    state.misses += 1;
                    return Ok(None);
                }
            }
        };

        let cas_path = self.cas_path(blake3_hex);
        let Ok(compressed) = fs::read(&cas_path) else {
            let mut state = self.state.lock().expect("l3 cache mutex poisoned");
            state.index.entries.remove(blake3_hex);
            state.misses += 1;
            let _ = self.persist_index(&state.index);
            return Ok(None);
        };

        let decompressed = decompress_bounded(
            &compressed,
            meta.compression,
            meta.uncompressed_bytes,
            self.cfg.limits.max_asset_bytes,
            blake3_hex,
        );
        let data = match decompressed {
            Ok(bytes) => bytes,
            Err(err) => {
                let _ = fs::remove_file(&cas_path);
                let mut state = self.state.lock().expect("l3 cache mutex poisoned");
                state.index.entries.remove(blake3_hex);
                let _ = self.persist_index(&state.index);
                return Err(err);
            }
        };

        let actual_hash = blake3::hash(&data).to_hex().to_string();
        if actual_hash != blake3_hex {
            let _ = fs::remove_file(&cas_path);
            let mut state = self.state.lock().expect("l3 cache mutex poisoned");
            state.index.entries.remove(blake3_hex);
            let _ = self.persist_index(&state.index);
            return Err(AssetIoError::IntegrityMismatch {
                path: blake3_hex.to_owned(),
                expected: blake3_hex.to_owned(),
                actual: actual_hash,
            });
        }

        let mut state = self.state.lock().expect("l3 cache mutex poisoned");
        state.index.next_seq += 1;
        let next_seq = state.index.next_seq;
        if let Some(entry) = state.index.entries.get_mut(blake3_hex) {
            entry.last_access_seq = next_seq;
            entry.hit_count += 1;
        }
        state.hits += 1;
        self.persist_index(&state.index)?;
        Ok(Some(data))
    }

    /// Atomically compresses and inserts `raw_bytes` keyed by `expected_blake3_hex`.
    /// Evicts unpinned entries according to hybrid LRU/LFU scoring when `max_bytes` is exceeded.
    pub fn put(
        &self,
        expected_blake3_hex: &str,
        raw_bytes: &[u8],
        pinned: bool,
    ) -> Result<(), AssetIoError> {
        validate_blake3_hex(expected_blake3_hex)?;
        self.cfg
            .limits
            .validate_size(expected_blake3_hex, raw_bytes.len() as u64)?;
        let actual_hash = blake3::hash(raw_bytes).to_hex().to_string();
        if actual_hash != expected_blake3_hex {
            return Err(AssetIoError::IntegrityMismatch {
                path: expected_blake3_hex.to_owned(),
                expected: expected_blake3_hex.to_owned(),
                actual: actual_hash,
            });
        }

        let compressed = compress_bounded(raw_bytes, self.cfg.compression, expected_blake3_hex)?;
        let stored_bytes = compressed.len() as u64;
        atomic_write_file(&self.cas_path(expected_blake3_hex), &compressed)?;

        let mut state = self.state.lock().expect("l3 cache mutex poisoned");
        state.index.next_seq += 1;
        let seq = state.index.next_seq;
        state.index.entries.insert(
            expected_blake3_hex.to_owned(),
            CacheEntryMeta {
                stored_bytes,
                uncompressed_bytes: raw_bytes.len() as u64,
                compression: self.cfg.compression,
                last_access_seq: seq,
                hit_count: 1,
                pinned,
            },
        );

        self.evict_over_budget(&mut state, expected_blake3_hex);
        self.persist_index(&state.index)
    }

    fn evict_over_budget(&self, state: &mut InnerState, protect_key: &str) {
        let mut total: u64 = state.index.entries.values().map(|e| e.stored_bytes).sum();
        while total > self.cfg.max_bytes {
            // Hybrid LFU/LRU deterministic eviction key: lowest (hit_count, last_access_seq, hash).
            let victim = state
                .index
                .entries
                .iter()
                .filter(|(k, m)| !m.pinned && k.as_str() != protect_key)
                .min_by(|(ka, a), (kb, b)| {
                    (a.hit_count, a.last_access_seq, ka.as_str()).cmp(&(
                        b.hit_count,
                        b.last_access_seq,
                        kb.as_str(),
                    ))
                })
                .map(|(k, _)| k.clone());
            let Some(victim_key) = victim else {
                break;
            };
            if let Some(removed) = state.index.entries.remove(&victim_key) {
                total = total.saturating_sub(removed.stored_bytes);
                let _ = fs::remove_file(self.cas_path(&victim_key));
                state.evictions += 1;
            }
        }
    }

    fn cas_path(&self, blake3_hex: &str) -> PathBuf {
        self.cfg.cache_dir.join(format!("{blake3_hex}.cas"))
    }

    fn persist_index(&self, index: &CacheIndex) -> Result<(), AssetIoError> {
        let bytes = serde_json::to_vec_pretty(index).map_err(|err| AssetIoError::IoFailure {
            path: INDEX_FILE.to_owned(),
            detail: err.to_string(),
        })?;
        atomic_write_file(&self.cfg.cache_dir.join(INDEX_FILE), &bytes)
    }
}

/// Compresses `raw` using the selected codec (`None`, `Lz4`, or `Zstd`).
pub fn compress_bounded(
    raw: &[u8],
    codec: CacheCompression,
    label: &str,
) -> Result<Vec<u8>, AssetIoError> {
    match codec {
        CacheCompression::None => Ok(raw.to_vec()),
        CacheCompression::Lz4 => Ok(lz4_flex::block::compress_prepend_size(raw)),
        CacheCompression::Zstd => {
            zstd::stream::encode_all(Cursor::new(raw), 3).map_err(|err| AssetIoError::IoFailure {
                path: label.to_owned(),
                detail: format!("zstd compress failed: {err}"),
            })
        }
    }
}

/// Safely decompresses `data` with a hard ceiling `max_bytes` to block decompression bombs.
pub fn decompress_bounded(
    data: &[u8],
    codec: CacheCompression,
    expected_uncompressed: u64,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, AssetIoError> {
    if expected_uncompressed > max_bytes {
        return Err(AssetIoError::SizeLimitExceeded {
            path: label.to_owned(),
            size_bytes: expected_uncompressed,
            max_bytes,
        });
    }
    match codec {
        CacheCompression::None => {
            if data.len() as u64 > max_bytes {
                return Err(AssetIoError::SizeLimitExceeded {
                    path: label.to_owned(),
                    size_bytes: data.len() as u64,
                    max_bytes,
                });
            }
            Ok(data.to_vec())
        }
        CacheCompression::Lz4 => {
            if data.len() < 4 {
                return Err(AssetIoError::IoFailure {
                    path: label.to_owned(),
                    detail: "lz4 payload truncated".to_owned(),
                });
            }
            let declared = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as u64;
            if declared > max_bytes {
                return Err(AssetIoError::SizeLimitExceeded {
                    path: label.to_owned(),
                    size_bytes: declared,
                    max_bytes,
                });
            }
            let out = lz4_flex::block::decompress_size_prepended(data).map_err(|err| {
                AssetIoError::IoFailure {
                    path: label.to_owned(),
                    detail: format!("lz4 decompress failed: {err}"),
                }
            })?;
            if out.len() as u64 > max_bytes {
                return Err(AssetIoError::SizeLimitExceeded {
                    path: label.to_owned(),
                    size_bytes: out.len() as u64,
                    max_bytes,
                });
            }
            Ok(out)
        }
        CacheCompression::Zstd => {
            let mut decoder = zstd::stream::Decoder::new(Cursor::new(data)).map_err(|err| {
                AssetIoError::IoFailure {
                    path: label.to_owned(),
                    detail: format!("zstd decoder init failed: {err}"),
                }
            })?;
            let mut out = Vec::new();
            let mut buf = [0u8; 16 * 1024];
            loop {
                let n = std::io::Read::read(&mut decoder, &mut buf).map_err(|err| {
                    AssetIoError::IoFailure {
                        path: label.to_owned(),
                        detail: format!("zstd decompress failed: {err}"),
                    }
                })?;
                if n == 0 {
                    break;
                }
                let next_len = out.len() as u64 + n as u64;
                if next_len > max_bytes {
                    return Err(AssetIoError::SizeLimitExceeded {
                        path: label.to_owned(),
                        size_bytes: next_len,
                        max_bytes,
                    });
                }
                out.extend_from_slice(&buf[..n]);
            }
            Ok(out)
        }
    }
}

#[allow(dead_code)]
fn _path_exists(p: &Path) -> bool {
    p.is_file()
}
