use core_schema::{AssetIoError, SignedAssetManifest, normalize_logical_path};
use ed25519_dalek::{Signature, VerifyingKey};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Read-only local filesystem implementation of [`core_schema::VirtualAssetIo`] (`ADR-007`).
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

impl core_schema::VirtualAssetIo for LocalFsProvider {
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

/// Verifies a [`SignedAssetManifest`] against a trusted Ed25519 public key (`ADR-007`).
pub fn verify_signed_manifest_bytes(
    signed: &SignedAssetManifest,
    expected_public_key: &[u8; 32],
) -> Result<(), AssetIoError> {
    let embedded_pk = decode_hex_array::<32>(&signed.signer_public_key_hex).map_err(|detail| {
        AssetIoError::SignatureInvalid {
            detail: format!("invalid signer public key hex: {detail}"),
        }
    })?;
    if &embedded_pk != expected_public_key {
        return Err(AssetIoError::SignatureInvalid {
            detail: "signer public key does not match trusted key".to_owned(),
        });
    }

    let sig_bytes = decode_hex_array::<64>(&signed.signature_hex).map_err(|detail| {
        AssetIoError::SignatureInvalid {
            detail: format!("invalid signature hex: {detail}"),
        }
    })?;
    let verifying_key = VerifyingKey::from_bytes(expected_public_key).map_err(|err| {
        AssetIoError::SignatureInvalid {
            detail: err.to_string(),
        }
    })?;
    let canonical =
        serde_json::to_vec(&signed.manifest).map_err(|err| AssetIoError::SignatureInvalid {
            detail: format!("canonical manifest serialization failed: {err}"),
        })?;

    let actual_hash = blake3::hash(&canonical).to_hex().to_string();
    if actual_hash != signed.canonical_manifest_blake3 {
        return Err(AssetIoError::IntegrityMismatch {
            path: "asset_manifest.json".to_owned(),
            expected: signed.canonical_manifest_blake3.clone(),
            actual: actual_hash,
        });
    }

    let signature = Signature::from_bytes(&sig_bytes);
    verifying_key
        .verify_strict(&canonical, &signature)
        .map_err(|err| AssetIoError::SignatureInvalid {
            detail: err.to_string(),
        })?;
    Ok(())
}

/// Validates that `hash_hex` is strictly a 64-character lowercase hex BLAKE3 digest.
pub(crate) fn validate_blake3_hex(hash_hex: &str) -> Result<(), AssetIoError> {
    if hash_hex.len() != 64
        || !hash_hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(AssetIoError::InvalidLogicalPath {
            path: hash_hex.to_owned(),
            reason: "expected 64 lowercase hex characters for BLAKE3 CAS key".to_owned(),
        });
    }
    Ok(())
}

/// Crash-safe atomic file write via temp file in the same directory + `sync_all` + `rename`.
pub(crate) fn atomic_write_file(target: &Path, bytes: &[u8]) -> Result<(), AssetIoError> {
    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("blob");
    let temp = target.with_file_name(format!(".{fname}.{}.tmp", std::process::id()));
    let path_str = target.display().to_string();
    {
        let mut file = File::create(&temp).map_err(|err| AssetIoError::IoFailure {
            path: path_str.clone(),
            detail: err.to_string(),
        })?;
        file.write_all(bytes)
            .map_err(|err| AssetIoError::IoFailure {
                path: path_str.clone(),
                detail: err.to_string(),
            })?;
        file.sync_all().map_err(|err| AssetIoError::IoFailure {
            path: path_str.clone(),
            detail: err.to_string(),
        })?;
    }
    fs::rename(&temp, target).map_err(|err| AssetIoError::IoFailure {
        path: path_str,
        detail: err.to_string(),
    })?;
    Ok(())
}

pub(crate) fn decode_hex_array<const N: usize>(hex: &str) -> Result<[u8; N], String> {
    if hex.len() != N * 2 {
        return Err(format!("expected {} hex chars, got {}", N * 2, hex.len()));
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = nibble(bytes[i * 2])?;
        let lo = nibble(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("non-hex byte 0x{b:02x}")),
    }
}
