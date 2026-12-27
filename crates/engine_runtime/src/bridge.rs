//! Thread-safe live hot-reload event bridge connecting `AutoCookWatcher`, Blender Live-Link,
//! and future `studio_web` clients to the running engine loop (`Phase 1-C`).

use core_schema::HotReloadEvent;
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Cloneable channel endpoint delivering [`HotReloadEvent`] notifications without blocking rendering.
#[derive(Clone)]
pub struct HotReloadBridge {
    tx: Sender<HotReloadEvent>,
    rx: Receiver<HotReloadEvent>,
    seq: Arc<AtomicU64>,
    received_count: Arc<AtomicU64>,
}

impl Default for HotReloadBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl HotReloadBridge {
    pub fn new() -> Self {
        let (tx, rx) = unbounded();
        Self {
            tx,
            rx,
            seq: Arc::new(AtomicU64::new(1)),
            received_count: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Publishes a hot-reload event with a monotonically increasing sequence number.
    pub fn publish(
        &self,
        logical_path: impl Into<String>,
        extension: impl Into<String>,
        content_blake3: impl Into<String>,
        absolute_path: impl Into<String>,
    ) -> u64 {
        let sequence = self.seq.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(HotReloadEvent {
            sequence,
            logical_path: logical_path.into(),
            extension: extension.into(),
            content_blake3: content_blake3.into(),
            absolute_path: absolute_path.into(),
        });
        sequence
    }

    /// Non-blockingly drains all pending hot-reload events queued since the last frame.
    pub fn drain_events(&self) -> Vec<HotReloadEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            self.received_count.fetch_add(1, Ordering::Relaxed);
            out.push(ev);
        }
        out
    }

    pub fn total_received(&self) -> u64 {
        self.received_count.load(Ordering::Relaxed)
    }
}
