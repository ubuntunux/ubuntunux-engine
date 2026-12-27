//! Layer 2 runtime shell (`engine_runtime`): read-only VFS, fixed-timestep clock,
//! unified windowed/headless execution loop, and graceful shutdown controller.
//!
//! Strictly `unsafe_code = "forbid"`.

mod clock;
mod runner;
mod shutdown;
mod vfs;

pub use clock::{FixedTimestepClock, monotonic_now};
pub use runner::{InputEvent, LoopConfig, RuntimeApp, RuntimeError, RuntimeKey, run_engine_loop};
pub use shutdown::{LifecyclePhase, RunMode, RunSummary, ShutdownController, ShutdownReason};
pub use vfs::LocalFsProvider;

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
