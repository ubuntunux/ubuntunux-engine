use super::l3_cache::{compress_bounded, decompress_bounded};
use super::local_fs::{atomic_write_file, decode_hex_array, verify_signed_manifest_bytes};
use core_schema::{
    AssetIoError, CacheCompression, DataOnlyLimits, SignedAssetManifest, VirtualAssetIo,
};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"UBPK";
const PAK_VERSION: u32 = 1;

#[derive(Clone, Debug)]
struct ChunkRecord {
    data_offset: u64,
    compressed_len: u64,
    uncompressed_len: u64,
    compression: CacheCompression,
    blake3: [u8; 32],
}

/// Builder for deterministic signed `UBPK` v1 pak archives (`ADR-007`).
pub struct PakBuilder;

impl PakBuilder {
    /// Packs every entry listed in `signed_manifest` from `root_dir` into `out_pak` atomically.
    pub fn build_from_dir(
        root_dir: &Path,
        signed_manifest: &SignedAssetManifest,
        compression: CacheCompression,
        out_pak: &Path,
    ) -> Result<u64, AssetIoError> {
        Self::build_with_reader(signed_manifest, compression, out_pak, |logical_path| {
            let full_path = root_dir.join(logical_path);
            fs::read(&full_path).map_err(|err| AssetIoError::IoFailure {
                path: full_path.display().to_string(),
                detail: err.to_string(),
            })
        })
    }

    /// Packs every entry listed in `signed_manifest` by reading through a [`VirtualAssetIo`]
    /// (e.g. a layered game-over-engine VFS) so overrides are merged at package time (`ADR-012`).
    pub fn build_from_vfs(
        io: &dyn VirtualAssetIo,
        signed_manifest: &SignedAssetManifest,
        compression: CacheCompression,
        out_pak: &Path,
    ) -> Result<u64, AssetIoError> {
        Self::build_with_reader(signed_manifest, compression, out_pak, |logical_path| {
            io.read_bytes(logical_path)
        })
    }

    fn build_with_reader<F>(
        signed_manifest: &SignedAssetManifest,
        compression: CacheCompression,
        out_pak: &Path,
        read_entry: F,
    ) -> Result<u64, AssetIoError>
    where
        F: Fn(&str) -> Result<Vec<u8>, AssetIoError>,
    {
        let manifest_bytes =
            serde_json::to_vec(signed_manifest).map_err(|err| AssetIoError::IoFailure {
                path: out_pak.display().to_string(),
                detail: err.to_string(),
            })?;

        let mut records: Vec<(String, ChunkRecord)> = Vec::new();
        let mut payload_blob = Vec::new();

        for (logical_path, entry) in &signed_manifest.manifest.entries {
            let raw = read_entry(logical_path)?;
            let actual_hash = *blake3::hash(&raw).as_bytes();
            let expected_hash =
                decode_hex_array::<32>(&entry.content_blake3).map_err(|detail| {
                    AssetIoError::IntegrityMismatch {
                        path: logical_path.clone(),
                        expected: entry.content_blake3.clone(),
                        actual: detail,
                    }
                })?;
            if actual_hash != expected_hash {
                return Err(AssetIoError::IntegrityMismatch {
                    path: logical_path.clone(),
                    expected: entry.content_blake3.clone(),
                    actual: blake3::Hash::from_bytes(actual_hash).to_hex().to_string(),
                });
            }

            let compressed = compress_bounded(&raw, compression, logical_path)?;
            let data_offset = payload_blob.len() as u64;
            let compressed_len = compressed.len() as u64;
            payload_blob.extend_from_slice(&compressed);

            records.push((
                logical_path.clone(),
                ChunkRecord {
                    data_offset,
                    compressed_len,
                    uncompressed_len: raw.len() as u64,
                    compression,
                    blake3: actual_hash,
                },
            ));
        }

        let mut pak = Vec::new();
        pak.extend_from_slice(MAGIC);
        pak.extend_from_slice(&PAK_VERSION.to_le_bytes());
        pak.extend_from_slice(&(manifest_bytes.len() as u64).to_le_bytes());
        pak.extend_from_slice(&manifest_bytes);

        pak.extend_from_slice(&(records.len() as u32).to_le_bytes());
        for (path, rec) in &records {
            let path_bytes = path.as_bytes();
            pak.extend_from_slice(&(path_bytes.len() as u32).to_le_bytes());
            pak.extend_from_slice(path_bytes);
            pak.extend_from_slice(&rec.data_offset.to_le_bytes());
            pak.extend_from_slice(&rec.compressed_len.to_le_bytes());
            pak.extend_from_slice(&rec.uncompressed_len.to_le_bytes());
            pak.push(rec.compression.tag());
            pak.extend_from_slice(&rec.blake3);
        }
        pak.extend_from_slice(&payload_blob);

        if let Some(parent) = out_pak.parent() {
            fs::create_dir_all(parent).map_err(|err| AssetIoError::IoFailure {
                path: parent.display().to_string(),
                detail: err.to_string(),
            })?;
        }
        atomic_write_file(out_pak, &pak)?;
        Ok(pak.len() as u64)
    }
}

/// Read-only `UBPK` archive provider implementing [`core_schema::VirtualAssetIo`].
/// Verifies optional Ed25519 manifest signature on open and BLAKE3 digest on every read.
pub struct PakChunkProvider {
    pak_path: PathBuf,
    manifest: SignedAssetManifest,
    payload_base: u64,
    records: BTreeMap<String, ChunkRecord>,
    limits: DataOnlyLimits,
}

impl PakChunkProvider {
    pub fn open(
        pak_path: &Path,
        verifying_key: Option<[u8; 32]>,
        limits: DataOnlyLimits,
    ) -> Result<Self, AssetIoError> {
        let mut file = File::open(pak_path).map_err(|err| AssetIoError::IoFailure {
            path: pak_path.display().to_string(),
            detail: err.to_string(),
        })?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header)
            .map_err(|err| AssetIoError::IoFailure {
                path: pak_path.display().to_string(),
                detail: format!("failed to read pak header: {err}"),
            })?;
        if &header[0..4] != MAGIC {
            return Err(AssetIoError::IoFailure {
                path: pak_path.display().to_string(),
                detail: "invalid UBPK magic bytes".to_owned(),
            });
        }
        let version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        if version != PAK_VERSION {
            return Err(AssetIoError::IoFailure {
                path: pak_path.display().to_string(),
                detail: format!("unsupported UBPK version {version}"),
            });
        }
        let manifest_len = u64::from_le_bytes(header[8..16].try_into().expect("8 bytes"));
        if manifest_len > limits.max_manifest_bytes {
            return Err(AssetIoError::SizeLimitExceeded {
                path: pak_path.display().to_string(),
                size_bytes: manifest_len,
                max_bytes: limits.max_manifest_bytes,
            });
        }

        let mut manifest_buf = vec![0u8; manifest_len as usize];
        file.read_exact(&mut manifest_buf)
            .map_err(|err| AssetIoError::IoFailure {
                path: pak_path.display().to_string(),
                detail: format!("failed to read embedded manifest: {err}"),
            })?;
        let manifest: SignedAssetManifest =
            serde_json::from_slice(&manifest_buf).map_err(|err| AssetIoError::IoFailure {
                path: pak_path.display().to_string(),
                detail: format!("invalid embedded manifest JSON: {err}"),
            })?;

        if let Some(pk) = verifying_key {
            verify_signed_manifest_bytes(&manifest, &pk)?;
        }

        let mut count_buf = [0u8; 4];
        file.read_exact(&mut count_buf)
            .map_err(|err| AssetIoError::IoFailure {
                path: pak_path.display().to_string(),
                detail: format!("failed to read chunk table count: {err}"),
            })?;
        let count = u32::from_le_bytes(count_buf) as usize;
        let mut records = BTreeMap::new();

        for _ in 0..count {
            let mut len_buf = [0u8; 4];
            file.read_exact(&mut len_buf)
                .map_err(|err| AssetIoError::IoFailure {
                    path: pak_path.display().to_string(),
                    detail: format!("failed to read chunk path length: {err}"),
                })?;
            let path_len = u32::from_le_bytes(len_buf) as usize;
            if path_len > 4096 {
                return Err(AssetIoError::SizeLimitExceeded {
                    path: pak_path.display().to_string(),
                    size_bytes: path_len as u64,
                    max_bytes: 4096,
                });
            }
            let mut path_bytes = vec![0u8; path_len];
            file.read_exact(&mut path_bytes)
                .map_err(|err| AssetIoError::IoFailure {
                    path: pak_path.display().to_string(),
                    detail: format!("failed to read chunk path: {err}"),
                })?;
            let raw_path =
                String::from_utf8(path_bytes).map_err(|err| AssetIoError::IoFailure {
                    path: pak_path.display().to_string(),
                    detail: format!("non-utf8 path in pak table: {err}"),
                })?;
            let norm_path = limits.validate_path(&raw_path)?;

            let mut fixed = [0u8; 57];
            file.read_exact(&mut fixed)
                .map_err(|err| AssetIoError::IoFailure {
                    path: pak_path.display().to_string(),
                    detail: format!("failed to read chunk metadata: {err}"),
                })?;
            let data_offset = u64::from_le_bytes(fixed[0..8].try_into().expect("8"));
            let compressed_len = u64::from_le_bytes(fixed[8..16].try_into().expect("8"));
            let uncompressed_len = u64::from_le_bytes(fixed[16..24].try_into().expect("8"));
            let compression =
                CacheCompression::from_tag(fixed[24]).ok_or_else(|| AssetIoError::IoFailure {
                    path: norm_path.clone(),
                    detail: format!("unknown compression tag {}", fixed[24]),
                })?;
            let mut blake3 = [0u8; 32];
            blake3.copy_from_slice(&fixed[25..57]);

            records.insert(
                norm_path,
                ChunkRecord {
                    data_offset,
                    compressed_len,
                    uncompressed_len,
                    compression,
                    blake3,
                },
            );
        }

        let payload_base = file
            .stream_position()
            .map_err(|err| AssetIoError::IoFailure {
                path: pak_path.display().to_string(),
                detail: err.to_string(),
            })?;

        Ok(Self {
            pak_path: pak_path.to_path_buf(),
            manifest,
            payload_base,
            records,
            limits,
        })
    }

    pub fn signed_manifest(&self) -> &SignedAssetManifest {
        &self.manifest
    }
}

impl core_schema::VirtualAssetIo for PakChunkProvider {
    fn read_bytes(&self, logical_path: &str) -> Result<Vec<u8>, AssetIoError> {
        let normalized = self.limits.validate_path(logical_path)?;
        let Some(rec) = self.records.get(&normalized) else {
            return Err(AssetIoError::NotFound { path: normalized });
        };
        self.limits
            .validate_size(&normalized, rec.uncompressed_len)?;
        self.limits.validate_size(&normalized, rec.compressed_len)?;

        let mut file = File::open(&self.pak_path).map_err(|err| AssetIoError::IoFailure {
            path: normalized.clone(),
            detail: err.to_string(),
        })?;
        file.seek(SeekFrom::Start(
            self.payload_base.saturating_add(rec.data_offset),
        ))
        .map_err(|err| AssetIoError::IoFailure {
            path: normalized.clone(),
            detail: err.to_string(),
        })?;
        let mut compressed = vec![0u8; rec.compressed_len as usize];
        file.read_exact(&mut compressed)
            .map_err(|err| AssetIoError::IoFailure {
                path: normalized.clone(),
                detail: err.to_string(),
            })?;

        let raw = decompress_bounded(
            &compressed,
            rec.compression,
            rec.uncompressed_len,
            self.limits.max_asset_bytes,
            &normalized,
        )?;
        let actual_hash = *blake3::hash(&raw).as_bytes();
        if actual_hash != rec.blake3 {
            return Err(AssetIoError::IntegrityMismatch {
                path: normalized,
                expected: blake3::Hash::from_bytes(rec.blake3).to_hex().to_string(),
                actual: blake3::Hash::from_bytes(actual_hash).to_hex().to_string(),
            });
        }
        Ok(raw)
    }

    fn exists(&self, logical_path: &str) -> bool {
        self.limits
            .validate_path(logical_path)
            .map(|norm| self.records.contains_key(&norm))
            .unwrap_or(false)
    }
}
