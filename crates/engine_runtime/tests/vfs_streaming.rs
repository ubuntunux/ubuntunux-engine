use core_ids::AssetGuid;
use core_math::Vec3;
use core_schema::{
    AssetIoError, AssetKind, AssetManifest, AssetManifestEntry, AssetMetrics, CacheCompression,
    DataOnlyLimits, SignedAssetManifest, VirtualAssetIo,
};
use ed25519_dalek::{Signer, SigningKey};
use engine_runtime::{
    AssetPlaceholderBank, AssetSlot, CameraMotionCone, FourLaneLoader, HttpCdnConfig,
    HttpCdnStreamCache, L2PriorityQueue, L3CacheConfig, L3DiskCache, PakBuilder, PakChunkProvider,
    PlaceholderKind, StreamRequest, compress_bounded, decompress_bounded,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

fn unique_tmp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "ubuntunux_vfs_stream_{tag}_{}_{n}",
        std::process::id()
    ))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn sign_test_manifest(manifest: AssetManifest, seed: [u8; 32]) -> (SignedAssetManifest, [u8; 32]) {
    let sk = SigningKey::from_bytes(&seed);
    let pk = sk.verifying_key().to_bytes();
    let canonical = serde_json::to_vec(&manifest).unwrap();
    let digest = blake3::hash(&canonical).to_hex().to_string();
    let sig = sk.sign(&canonical);
    (
        SignedAssetManifest {
            manifest,
            signer_public_key_hex: hex_encode(&pk),
            signature_hex: hex_encode(&sig.to_bytes()),
            canonical_manifest_blake3: digest,
        },
        pk,
    )
}

fn make_entry(logical_path: &str, bytes: &[u8]) -> AssetManifestEntry {
    AssetManifestEntry {
        guid: AssetGuid::from_logical_path(logical_path),
        logical_path: logical_path.to_owned(),
        kind: AssetKind::Other,
        size_bytes: bytes.len() as u64,
        content_blake3: blake3::hash(bytes).to_hex().to_string(),
        chunks: vec![],
        tags: vec![],
        dependencies: vec![],
        metrics: AssetMetrics::default(),
    }
}

#[test]
fn tls13_cdn_downloads_verifies_and_caches_in_l3_with_security_checks() {
    let tmp = unique_tmp_dir("tls13");
    let _ = fs::remove_dir_all(&tmp);

    let payload = b"GOLDEN_HAMMER_SECURE_CHUNK_PAYLOAD_".repeat(64);
    let payload_hash = blake3::hash(&payload).to_hex().to_string();
    let corrupt_payload = b"CORRUPTED_BYTES_SHOULD_FAIL_HASH";
    let corrupt_hash = blake3::hash(b"ORIGINAL_NOT_CORRUPT").to_hex().to_string();

    let mut entries = BTreeMap::new();
    entries.insert(
        "meshes/relic.bin".to_owned(),
        make_entry("meshes/relic.bin", &payload),
    );
    entries.insert(
        "meshes/tampered.bin".to_owned(),
        AssetManifestEntry {
            content_blake3: corrupt_hash.clone(),
            ..make_entry("meshes/tampered.bin", b"ORIGINAL_NOT_CORRUPT")
        },
    );
    entries.insert(
        "scripts/bad.so".to_owned(),
        make_entry("scripts/bad.so", b"ELF"),
    );

    let manifest = AssetManifest {
        schema_version: 1,
        manifest_revision: 1,
        root_label: "cdn_test".to_owned(),
        entries,
    };
    let (signed, trusted_pk) = sign_test_manifest(manifest, [42u8; 32]);

    // Generate self-signed TLS 1.3 cert for "localhost".
    let cert_key = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let cert_der = cert_key.cert.der().to_vec();
    let key_der = cert_key.signing_key.serialize_der();

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server_cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert_der.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
        )
        .unwrap();
    let server_cfg = Arc::new(server_cfg);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let p_hash = payload_hash.clone();
    let p_data = payload.clone();
    let c_hash = corrupt_hash.clone();
    let c_data = corrupt_payload.to_vec();

    let server_handle = thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let Ok(tcp) = stream else {
                break;
            };
            let conn = ServerConnection::new(server_cfg.clone()).unwrap();
            let mut tls = StreamOwned::new(conn, tcp);
            let mut req = [0u8; 2048];
            let n = tls.read(&mut req).unwrap_or(0);
            let req_text = String::from_utf8_lossy(&req[..n]);
            let first = req_text.lines().next().unwrap_or("");
            if first.contains(&p_hash) {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    p_data.len()
                );
                let _ = tls.write_all(hdr.as_bytes());
                let _ = tls.write_all(&p_data);
            } else if first.contains(&c_hash) {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    c_data.len()
                );
                let _ = tls.write_all(hdr.as_bytes());
                let _ = tls.write_all(&c_data);
            } else {
                let _ = tls.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            }
            let _ = tls.flush();
        }
    });

    let l3 = Arc::new(
        L3DiskCache::open(L3CacheConfig {
            cache_dir: tmp.join("l3"),
            max_bytes: 1024 * 1024,
            compression: CacheCompression::Zstd,
            limits: DataOnlyLimits::default(),
        })
        .unwrap(),
    );

    // Tampered manifest signature must be rejected immediately.
    let mut bad_signed = signed.clone();
    bad_signed.manifest.manifest_revision = 999;
    let bad_cdn = HttpCdnStreamCache::new(
        HttpCdnConfig {
            host: "localhost".to_owned(),
            port,
            base_path: "/chunks".to_owned(),
            expected_public_key: trusted_pk,
            limits: DataOnlyLimits::default(),
            custom_root_certs_der: vec![cert_der.clone()],
        },
        bad_signed,
        l3.clone(),
    );
    assert!(matches!(
        bad_cdn,
        Err(AssetIoError::IntegrityMismatch { .. })
    ));

    let cdn = HttpCdnStreamCache::new(
        HttpCdnConfig {
            host: "localhost".to_owned(),
            port,
            base_path: "/chunks".to_owned(),
            expected_public_key: trusted_pk,
            limits: DataOnlyLimits::default(),
            custom_root_certs_der: vec![cert_der],
        },
        signed,
        l3.clone(),
    )
    .unwrap();

    // First read fetches over TLS 1.3 and stores into L3.
    let first = cdn.read_bytes("meshes/relic.bin").unwrap();
    assert_eq!(first, payload);
    // Second read hits L3 cache without hitting network.
    let second = cdn.read_bytes("meshes/relic.bin").unwrap();
    assert_eq!(second, payload);

    // Corrupted chunk bytes from server must fail BLAKE3 check.
    let tampered_res = cdn.read_bytes("meshes/tampered.bin");
    assert!(matches!(
        tampered_res,
        Err(AssetIoError::IntegrityMismatch { .. })
    ));

    // Forbidden extension and traversal blocked before network.
    assert!(matches!(
        cdn.read_bytes("scripts/bad.so"),
        Err(AssetIoError::ForbiddenExtension { .. })
    ));
    assert!(matches!(
        cdn.read_bytes("../secret.bin"),
        Err(AssetIoError::InvalidLogicalPath { .. })
    ));

    let tel = cdn.telemetry();
    assert_eq!(tel.network_fetches, 1);
    assert_eq!(tel.l3_hits, 1);
    assert!(tel.security_rejections >= 3);

    server_handle.join().unwrap();
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn l3_cache_eviction_respects_pins_and_blocks_decompression_bombs() {
    let tmp = unique_tmp_dir("l3_evict");
    let _ = fs::remove_dir_all(&tmp);

    let a = b"ALPHA_NON_COMPRESSIBLE_1234567890_ABCDEF".to_vec();
    let b = b"BRAVO_NON_COMPRESSIBLE_0987654321_FEDCBA".to_vec();
    let c = b"CHARL_NON_COMPRESSIBLE_1122334455_XYZXYZ".to_vec();
    let ha = blake3::hash(&a).to_hex().to_string();
    let hb = blake3::hash(&b).to_hex().to_string();
    let hc = blake3::hash(&c).to_hex().to_string();

    let cache = L3DiskCache::open(L3CacheConfig {
        cache_dir: tmp.join("cas"),
        max_bytes: 95,
        compression: CacheCompression::None,
        limits: DataOnlyLimits::default(),
    })
    .unwrap();
    cache.put(&ha, &a, true).unwrap(); // pinned
    cache.put(&hb, &b, false).unwrap();
    cache.put(&hc, &c, false).unwrap(); // evicts unpinned b

    let stats = cache.stats();
    assert!(stats.evictions >= 1);
    assert!(cache.get(&ha).unwrap().is_some()); // pinned survived
    assert!(cache.get(&hb).unwrap().is_none()); // unpinned evicted

    // Decompression bomb / size cap check.
    let big = vec![7u8; 4096];
    let z = compress_bounded(&big, CacheCompression::Lz4, "bomb").unwrap();
    assert!(matches!(
        decompress_bounded(&z, CacheCompression::Lz4, 4096, 128, "bomb"),
        Err(AssetIoError::SizeLimitExceeded { .. })
    ));
    let zz = compress_bounded(&big, CacheCompression::Zstd, "bomb").unwrap();
    assert!(matches!(
        decompress_bounded(&zz, CacheCompression::Zstd, 4096, 128, "bomb"),
        Err(AssetIoError::SizeLimitExceeded { .. })
    ));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pak_provider_verifies_signatures_and_integrity() {
    let tmp = unique_tmp_dir("pak");
    let _ = fs::remove_dir_all(&tmp);
    let src = tmp.join("src");
    fs::create_dir_all(src.join("data")).unwrap();
    let content = b"{\"region\":\"crater_lake_rim\"}";
    fs::write(src.join("data/region.json"), content).unwrap();

    let mut entries = BTreeMap::new();
    entries.insert(
        "data/region.json".to_owned(),
        make_entry("data/region.json", content),
    );
    let manifest = AssetManifest {
        schema_version: 1,
        manifest_revision: 3,
        root_label: "pak_test".to_owned(),
        entries,
    };
    let (signed, pk) = sign_test_manifest(manifest, [9u8; 32]);
    let pak_path = tmp.join("bundle.ubpk");
    PakBuilder::build_from_dir(&src, &signed, CacheCompression::Lz4, &pak_path).unwrap();

    let pak = PakChunkProvider::open(&pak_path, Some(pk), DataOnlyLimits::default()).unwrap();
    assert!(pak.exists("data/region.json"));
    assert_eq!(pak.read_bytes("data/region.json").unwrap(), content);

    // Wrong verifying key rejected.
    let wrong_pk = [1u8; 32];
    assert!(matches!(
        PakChunkProvider::open(&pak_path, Some(wrong_pk), DataOnlyLimits::default()),
        Err(AssetIoError::SignatureInvalid { .. })
    ));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn four_lane_loader_and_l2_queue_handle_priority_epochs_and_swaps() {
    let mut mem = core_schema::InMemoryAssetIo::new();
    let floor_bytes = b"HFIELD_FLOOR_DATA".to_vec();
    let prop_bytes = b"PROP_TEXTURE_DATA".to_vec();
    mem.insert("terrain/arena.hfield", floor_bytes.clone())
        .unwrap();
    mem.insert("textures/prop.dds", prop_bytes.clone()).unwrap();

    let cone = CameraMotionCone {
        position: Vec3::zeros(),
        forward: Vec3::new(0.0, 0.0, 1.0),
        velocity: Vec3::new(0.0, 0.0, 10.0),
        fov_rad: 60.0_f32.to_radians(),
    };
    let mut q = L2PriorityQueue::new(1);
    q.push(
        StreamRequest {
            guid: AssetGuid::from_logical_path("stale.bin"),
            logical_path: "stale.bin".to_owned(),
            world_position: Vec3::new(0.0, 0.0, 5.0),
            bounding_radius: 1.0,
            epoch: 0,
            is_spatial_floor: false,
            placeholder_kind: PlaceholderKind::EmptyData,
        },
        &cone,
    );
    q.push(
        StreamRequest {
            guid: AssetGuid::from_logical_path("behind.bin"),
            logical_path: "behind.bin".to_owned(),
            world_position: Vec3::new(0.0, 0.0, -20.0),
            bounding_radius: 1.0,
            epoch: 1,
            is_spatial_floor: false,
            placeholder_kind: PlaceholderKind::EmptyData,
        },
        &cone,
    );
    q.push(
        StreamRequest {
            guid: AssetGuid::from_logical_path("ahead.bin"),
            logical_path: "ahead.bin".to_owned(),
            world_position: Vec3::new(0.0, 0.0, 10.0),
            bounding_radius: 1.0,
            epoch: 1,
            is_spatial_floor: false,
            placeholder_kind: PlaceholderKind::EmptyData,
        },
        &cone,
    );
    assert_eq!(q.cancelled_by_epoch(), 1);
    let (_, top) = q.pop_highest().unwrap();
    assert_eq!(top.logical_path, "ahead.bin");
    assert_eq!(q.advance_epoch(2), 1);

    let bank = Arc::new(AssetPlaceholderBank::new());
    let loader = FourLaneLoader::start(Arc::new(mem), bank.clone(), 4, 2);
    loader.set_epoch(2);

    let floor_guid = AssetGuid::from_logical_path("terrain/arena.hfield");
    let prop_guid = AssetGuid::from_logical_path("textures/prop.dds");

    // Stale request is cancelled immediately.
    loader.submit(StreamRequest {
        guid: AssetGuid::from_logical_path("textures/stale.dds"),
        logical_path: "textures/stale.dds".to_owned(),
        world_position: Vec3::zeros(),
        bounding_radius: 1.0,
        epoch: 1,
        is_spatial_floor: false,
        placeholder_kind: PlaceholderKind::Texture1x1Rgba,
    });
    loader.submit(StreamRequest {
        guid: prop_guid,
        logical_path: "textures/prop.dds".to_owned(),
        world_position: Vec3::new(0.0, 0.0, 10.0),
        bounding_radius: 1.0,
        epoch: 2,
        is_spatial_floor: false,
        placeholder_kind: PlaceholderKind::Texture1x1Rgba,
    });
    loader.submit(StreamRequest {
        guid: floor_guid,
        logical_path: "terrain/arena.hfield".to_owned(),
        world_position: Vec3::zeros(),
        bounding_radius: 20.0,
        epoch: 2,
        is_spatial_floor: true,
        placeholder_kind: PlaceholderKind::UnitProxyMesh,
    });

    // Placeholder is returned immediately prior to swap.
    assert!(matches!(
        bank.get_or_placeholder(floor_guid, PlaceholderKind::UnitProxyMesh),
        AssetSlot::Placeholder(_) | AssetSlot::Ready(_)
    ));

    for _ in 0..100 {
        loader.drain_ready_within_budget(1024 * 1024);
        if bank.is_ready(floor_guid) && bank.is_ready(prop_guid) {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    assert!(bank.is_ready(floor_guid));
    assert!(bank.is_ready(prop_guid));
    let m = loader.metrics();
    assert_eq!(m.completed, 2);
    assert!(m.cancelled_by_epoch >= 1);
    assert!(m.swaps_completed >= 2);
}
