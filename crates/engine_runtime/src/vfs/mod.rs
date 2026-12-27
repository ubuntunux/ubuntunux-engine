//! Read-only VFS providers, 3-tier CAS cache (`L3` disk / `L2` epoch queue / placeholders),
//! TLS 1.3 + Ed25519 + BLAKE3 streaming CDN cache, and 4-lane loader (`ADR-007`, `ADR-010`).

mod http_cdn;
mod l3_cache;
mod layer_stack;
mod local_fs;
mod pak_chunk;
mod streaming;

pub use http_cdn::{CdnTelemetry, HttpCdnConfig, HttpCdnStreamCache};
pub use l3_cache::{
    L3CacheConfig, L3CacheStats, L3DiskCache, compress_bounded, decompress_bounded,
};
pub use layer_stack::{AssetLayerStack, ResolvedAssetLayer, open_project_vfs};
pub use local_fs::{LocalFsProvider, verify_signed_manifest_bytes};
pub use pak_chunk::{PakBuilder, PakChunkProvider};
pub use streaming::{
    AssetPlaceholderBank, AssetSlot, CameraMotionCone, FourLaneLoader, FourLaneMetrics,
    L2PriorityQueue, PlaceholderKind, StreamRequest,
};
