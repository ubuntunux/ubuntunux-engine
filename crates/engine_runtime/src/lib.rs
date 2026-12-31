//! Layer 2 runtime shell (`engine_runtime`): read-only VFS, fixed-timestep clock,
//! unified windowed/headless execution loop, and graceful shutdown controller.
//!
//! Strictly `unsafe_code = "forbid"`.

mod audio;
mod audio_device;
mod bridge;
mod clock;
mod console_overlay;
pub mod display;
mod input_devices;
mod live_link;
mod net;
mod persistence;
mod platform;
mod runner;
mod runner_pipelined;
mod runner_types;
mod scene_loader;
mod shutdown;
mod studio;
mod studio_ws;
mod vfs;
mod watchdog;
mod watcher;

pub use audio::{
    AudioBus, AudioBusVolumes, AudioRuntimeError, DecodedAudioClip, MixTelemetry,
    SpatialAudioEngine3D, SpatialAudioInstance, decode_ogg_bytes, load_bank_from_vfs,
};
pub use audio_device::{
    AudioBackendMode, AudioCommand, AudioDeviceStatus, AudioMixerState, AudioRouteEntry,
    AudioTransientRecord, BgmCrossfadeController, CpalAudioOutput, SimAudioEvent, SimAudioRouter,
};
pub use bridge::HotReloadBridge;
pub use clock::{FixedTimestepClock, monotonic_now};
pub use console_overlay::{ConsoleExecReport, ConsoleLine, ConsoleLineLevel, DebugConsoleOverlay};
pub use input_devices::{
    ActionRebindTable, GamepadPoller, InputAction, InputAggregator, MouseButtonKind,
    RawMouseAccumulator,
};
pub use live_link::{LiveLinkAck, LiveLinkMessage, LiveLinkServer};
pub use net::{
    NetError, NetInputPacket, RollbackNetAdapter, UdpLoopbackPeer, verify_secure_upload,
};
pub use persistence::{
    GenericSaveState, OptionsUpscalerMode, PersistenceError, PersistenceStore, SaveDifficulty,
    SaveEnvelope, SaveLoadResult, SaveWriteReport, UserOptionsConfig, compute_payload_blake3,
    parse_options_tolerant, parse_save_tolerant,
};
pub use platform::{
    CursorGrabController, GamepadAction, GamepadRebindMap, SwapchainRecoveryState,
    TransferQueueCoordinator, TwoFrameRenderRing,
};
pub use runner::run_engine_loop;
pub use runner_pipelined::{PipelinedRingReport, run_pipelined_two_frame_ring};
pub use runner_types::{
    ExecutionThreadingMode, InputEvent, LoopConfig, RuntimeApp, RuntimeError, RuntimeKey,
};
pub use scene_loader::{
    HeightFieldDto, LoadedSceneActor, LoadedSceneRuntime, MatInstDto, ModelColliderDto,
    ModelFileDto, ModelSocketDto, SceneActorDto, SceneFileDto, SceneLightDto, SceneRuntimeLoader,
};
pub use shutdown::{LifecyclePhase, RunMode, RunSummary, ShutdownController, ShutdownReason};
pub use studio::{
    StudioCurve, StudioCurvePoint, StudioPreset, StudioServer, StudioStateSnapshot, StudioWsMessage,
};
pub use studio_ws::{WsFrame, read_ws_frame, write_ws_frame, ws_client_connect};
pub use vfs::{
    AssetLayerStack, AssetPlaceholderBank, AssetSlot, CameraMotionCone, CdnTelemetry,
    FourLaneLoader, FourLaneMetrics, HttpCdnConfig, HttpCdnStreamCache, L2PriorityQueue,
    L3CacheConfig, L3CacheStats, L3DiskCache, LocalFsProvider, PakBuilder, PakChunkProvider,
    PlaceholderKind, ResolvedAssetLayer, StreamRequest, compress_bounded, decompress_bounded,
    open_project_vfs, verify_signed_manifest_bytes,
};
pub use watchdog::{PlaytestWatchdog, WatchdogFrameSample, WatchdogReport, WatchdogThresholds};
pub use watcher::AutoCookWatcher;

#[cfg(test)]
mod tests {
    use super::*;
    use core_schema::VirtualAssetIo;
    use std::fs;

    #[test]
    fn fixed_timestep_clock_accumulates_and_caps_hitches() {
        let mut clock = FixedTimestepClock::new(0.02, 4);
        assert_eq!(clock.accumulate(0.01), 0);
        assert!((clock.alpha() - 0.5).abs() < 1e-5);
        assert_eq!(clock.accumulate(0.035), 2);
        assert!((clock.alpha() - 0.25).abs() < 1e-5);
        assert_eq!(clock.elapsed_fixed_steps(), 2);
        // Huge hitch capped at 4 steps
        assert_eq!(clock.accumulate(2.0), 4);
        clock.reset();
        assert_eq!(clock.alpha(), 0.0);
    }

    #[test]
    fn shutdown_controller_records_first_reason_only() {
        let ctrl = ShutdownController::new();
        assert!(!ctrl.is_requested());
        assert_eq!(ctrl.reason(), None);
        ctrl.request(ShutdownReason::UserEscape);
        ctrl.request(ShutdownReason::WindowClosed);
        assert!(ctrl.is_requested());
        assert_eq!(ctrl.reason(), Some(ShutdownReason::UserEscape));
    }

    #[test]
    fn local_fs_provider_supports_mounts_and_blocks_traversal() {
        let tmp = std::env::temp_dir().join(format!("ubuntunux_vfs_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("sub")).unwrap();
        fs::write(tmp.join("sub/hello.bin"), b"OK").unwrap();

        let mut vfs = LocalFsProvider::new();
        vfs.add_mount("stoneage", &tmp);

        assert!(vfs.exists("stoneage/sub/hello.bin"));
        assert_eq!(vfs.read_bytes("stoneage/sub/hello.bin").unwrap(), b"OK");
        assert!(vfs.read_bytes("stoneage/../../etc/passwd").is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
