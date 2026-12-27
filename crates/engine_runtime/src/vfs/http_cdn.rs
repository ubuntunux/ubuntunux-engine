use super::l3_cache::L3DiskCache;
use super::local_fs::verify_signed_manifest_bytes;
use core_schema::{AssetIoError, DataOnlyLimits, SignedAssetManifest};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rustls_pki_types::{CertificateDer, ServerName};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

/// Configuration for [`HttpCdnStreamCache`] enforcing TLS 1.3 + Ed25519 + BLAKE3 (`ADR-007`).
#[derive(Clone, Debug)]
pub struct HttpCdnConfig {
    pub host: String,
    pub port: u16,
    pub base_path: String,
    pub expected_public_key: [u8; 32],
    pub limits: DataOnlyLimits,
    /// Optional DER-encoded root CA certificates (used for hermetic localhost TLS 1.3 tests).
    pub custom_root_certs_der: Vec<Vec<u8>>,
}

/// Runtime security and cache telemetry for [`HttpCdnStreamCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CdnTelemetry {
    pub l3_hits: u64,
    pub network_fetches: u64,
    pub bytes_downloaded: u64,
    pub security_rejections: u64,
}

/// Secure TLS 1.3 CDN streaming provider backed by an atomic [`L3DiskCache`].
pub struct HttpCdnStreamCache {
    cfg: HttpCdnConfig,
    manifest: SignedAssetManifest,
    l3_cache: Arc<L3DiskCache>,
    tls_config: Arc<ClientConfig>,
    telemetry: Mutex<CdnTelemetry>,
}

impl HttpCdnStreamCache {
    pub fn new(
        cfg: HttpCdnConfig,
        signed_manifest: SignedAssetManifest,
        l3_cache: Arc<L3DiskCache>,
    ) -> Result<Self, AssetIoError> {
        verify_signed_manifest_bytes(&signed_manifest, &cfg.expected_public_key)?;

        let mut root_store = RootCertStore::empty();
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        for cert_der in &cfg.custom_root_certs_der {
            root_store
                .add(CertificateDer::from(cert_der.clone()))
                .map_err(|err| AssetIoError::SignatureInvalid {
                    detail: format!("invalid custom root cert DER: {err}"),
                })?;
        }

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls_config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|err| AssetIoError::IoFailure {
                path: cfg.host.clone(),
                detail: format!("failed to configure TLS 1.3: {err}"),
            })?
            .with_root_certificates(root_store)
            .with_no_client_auth();

        Ok(Self {
            cfg,
            manifest: signed_manifest,
            l3_cache,
            tls_config: Arc::new(tls_config),
            telemetry: Mutex::new(CdnTelemetry::default()),
        })
    }

    pub fn telemetry(&self) -> CdnTelemetry {
        *self.telemetry.lock().expect("cdn telemetry mutex poisoned")
    }

    fn fetch_tls13_chunk(
        &self,
        path_label: &str,
        blake3_hex: &str,
    ) -> Result<Vec<u8>, AssetIoError> {
        let server_name = ServerName::try_from(self.cfg.host.clone()).map_err(|err| {
            AssetIoError::InvalidLogicalPath {
                path: self.cfg.host.clone(),
                reason: format!("invalid TLS server name: {err}"),
            }
        })?;
        let addr = format!("{}:{}", self.cfg.host, self.cfg.port);
        let tcp = TcpStream::connect(&addr).map_err(|err| AssetIoError::IoFailure {
            path: path_label.to_owned(),
            detail: format!("connect {addr} failed: {err}"),
        })?;
        let conn = ClientConnection::new(self.tls_config.clone(), server_name).map_err(|err| {
            AssetIoError::IoFailure {
                path: path_label.to_owned(),
                detail: format!("TLS 1.3 client init failed: {err}"),
            }
        })?;
        let mut tls = StreamOwned::new(conn, tcp);

        let prefix = self.cfg.base_path.trim_end_matches('/');
        let req = format!(
            "GET {prefix}/{blake3_hex} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n\r\n",
            self.cfg.host, self.cfg.port
        );
        tls.write_all(req.as_bytes())
            .map_err(|err| AssetIoError::IoFailure {
                path: path_label.to_owned(),
                detail: format!("HTTP request write failed: {err}"),
            })?;
        tls.flush().map_err(|err| AssetIoError::IoFailure {
            path: path_label.to_owned(),
            detail: format!("HTTP flush failed: {err}"),
        })?;

        let max_bytes = self.cfg.limits.max_asset_bytes;
        let max_total = max_bytes.saturating_add(64 * 1024);
        let mut response = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match tls.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if (response.len() as u64).saturating_add(n as u64) > max_total {
                        return Err(AssetIoError::SizeLimitExceeded {
                            path: path_label.to_owned(),
                            size_bytes: response.len() as u64 + n as u64,
                            max_bytes,
                        });
                    }
                    response.extend_from_slice(&buf[..n]);
                }
                Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(err) => {
                    return Err(AssetIoError::IoFailure {
                        path: path_label.to_owned(),
                        detail: format!("TLS read failed: {err}"),
                    });
                }
            }
        }

        let header_end = response
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| AssetIoError::IoFailure {
                path: path_label.to_owned(),
                detail: "malformed HTTP response (missing header terminator)".to_owned(),
            })?;
        let header_str =
            std::str::from_utf8(&response[..header_end]).map_err(|_| AssetIoError::IoFailure {
                path: path_label.to_owned(),
                detail: "non-UTF8 HTTP response headers".to_owned(),
            })?;
        let status_line = header_str.lines().next().unwrap_or("");
        if !status_line.contains(" 200 ") {
            return Err(AssetIoError::NotFound {
                path: format!("{path_label} ({status_line})"),
            });
        }
        let body = &response[header_end + 4..];
        self.cfg
            .limits
            .validate_size(path_label, body.len() as u64)?;
        Ok(body.to_vec())
    }
}

impl core_schema::VirtualAssetIo for HttpCdnStreamCache {
    fn read_bytes(&self, logical_path: &str) -> Result<Vec<u8>, AssetIoError> {
        let normalized = match self.cfg.limits.validate_path(logical_path) {
            Ok(p) => p,
            Err(err) => {
                self.telemetry
                    .lock()
                    .expect("cdn telemetry mutex poisoned")
                    .security_rejections += 1;
                return Err(err);
            }
        };

        let Some(entry) = self.manifest.manifest.entries.get(&normalized) else {
            return Err(AssetIoError::NotFound { path: normalized });
        };
        if let Err(err) = self.cfg.limits.validate_size(&normalized, entry.size_bytes) {
            self.telemetry
                .lock()
                .expect("cdn telemetry mutex poisoned")
                .security_rejections += 1;
            return Err(err);
        }

        if let Some(cached) = self.l3_cache.get(&entry.content_blake3)? {
            self.telemetry
                .lock()
                .expect("cdn telemetry mutex poisoned")
                .l3_hits += 1;
            return Ok(cached);
        }

        let downloaded = match self.fetch_tls13_chunk(&normalized, &entry.content_blake3) {
            Ok(b) => b,
            Err(err) => {
                if matches!(err, AssetIoError::SizeLimitExceeded { .. }) {
                    self.telemetry
                        .lock()
                        .expect("cdn telemetry mutex poisoned")
                        .security_rejections += 1;
                }
                return Err(err);
            }
        };

        let actual_hash = blake3::hash(&downloaded).to_hex().to_string();
        if actual_hash != entry.content_blake3 {
            self.telemetry
                .lock()
                .expect("cdn telemetry mutex poisoned")
                .security_rejections += 1;
            return Err(AssetIoError::IntegrityMismatch {
                path: normalized,
                expected: entry.content_blake3.clone(),
                actual: actual_hash,
            });
        }

        self.l3_cache
            .put(&entry.content_blake3, &downloaded, false)?;
        let mut tel = self.telemetry.lock().expect("cdn telemetry mutex poisoned");
        tel.network_fetches += 1;
        tel.bytes_downloaded += downloaded.len() as u64;
        Ok(downloaded)
    }

    fn exists(&self, logical_path: &str) -> bool {
        self.cfg
            .limits
            .validate_path(logical_path)
            .map(|norm| self.manifest.manifest.entries.contains_key(&norm))
            .unwrap_or(false)
    }
}
