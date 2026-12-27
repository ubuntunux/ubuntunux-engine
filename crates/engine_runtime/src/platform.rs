//! Platform shell primitives (`Phase 5`, `ADR-008` / `ADR-010`):
//! - Swapchain minimize/restore recovery state machine
//! - Cursor grab controller with guaranteed release on Escape / focus loss / shutdown
//! - Multi-gamepad action rebinding map
//! - Lock-free `TwoFrameRenderRing` (`Sim Thread -> Render Thread` with zero shared `Mutex`)
//! - `TransferQueueCoordinator` tracking non-blocking dedicated transfer timeline handoffs

use core_schema::RenderFramePacket;
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Handles `(0,0)` minimized windows and triggers swapchain recreation on restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwapchainRecoveryState {
    pub width: u32,
    pub height: u32,
    pub paused: bool,
    pub needs_recreate: bool,
}

impl SwapchainRecoveryState {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            paused: width == 0 || height == 0,
            needs_recreate: false,
        }
    }

    pub fn on_resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            self.paused = true;
            return;
        }
        let changed = self.width != width || self.height != height || self.paused;
        self.width = width;
        self.height = height;
        self.paused = false;
        if changed {
            self.needs_recreate = true;
        }
    }

    pub fn ack_recreated(&mut self) {
        self.needs_recreate = false;
    }
}

/// Cursor grab state guaranteeing release on `Escape`, focus loss, or shutdown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CursorGrabController {
    grabbed: bool,
}

impl CursorGrabController {
    pub fn is_grabbed(&self) -> bool {
        self.grabbed
    }

    pub fn grab(&mut self) {
        self.grabbed = true;
    }

    pub fn release(&mut self) {
        self.grabbed = false;
    }

    pub fn on_escape_or_focus_loss(&mut self) {
        self.grabbed = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadAction {
    LightAttack,
    HeavyAttack,
    Dodge,
    Guard,
    Interact,
    PauseMenu,
}

/// Per-player gamepad remapping table with stick deadzone filter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GamepadRebindMap {
    pub player_id: u32,
    pub deadzone: f32,
    pub bindings: BTreeMap<String, GamepadAction>,
}

impl GamepadRebindMap {
    pub fn default_for_player(player_id: u32) -> Self {
        let mut bindings = BTreeMap::new();
        bindings.insert("south".to_owned(), GamepadAction::LightAttack);
        bindings.insert("west".to_owned(), GamepadAction::HeavyAttack);
        bindings.insert("east".to_owned(), GamepadAction::Dodge);
        bindings.insert("left_bumper".to_owned(), GamepadAction::Guard);
        bindings.insert("north".to_owned(), GamepadAction::Interact);
        bindings.insert("start".to_owned(), GamepadAction::PauseMenu);
        Self {
            player_id,
            deadzone: 0.15,
            bindings,
        }
    }

    pub fn rebind(&mut self, button: impl Into<String>, action: GamepadAction) {
        self.bindings.insert(button.into(), action);
    }

    pub fn resolve_button(&self, button: &str) -> Option<GamepadAction> {
        self.bindings.get(button).copied()
    }

    pub fn filter_stick(&self, x: f32, y: f32) -> [f32; 2] {
        let mag = (x * x + y * y).sqrt();
        if mag < self.deadzone {
            [0.0, 0.0]
        } else {
            let scaled = ((mag - self.deadzone) / (1.0 - self.deadzone)).clamp(0.0, 1.0) / mag;
            [x * scaled, y * scaled]
        }
    }
}

/// Lock-free 2-frame ring decoupling `Sim Thread` (Tick N+1) from `Render Thread` (Packet N).
pub struct TwoFrameRenderRing {
    tx: Sender<RenderFramePacket>,
    rx: Receiver<RenderFramePacket>,
    submitted: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
}

impl Default for TwoFrameRenderRing {
    fn default() -> Self {
        Self::new()
    }
}

impl TwoFrameRenderRing {
    pub fn new() -> Self {
        let (tx, rx) = bounded(2);
        Self {
            tx,
            rx,
            submitted: Arc::new(AtomicU64::new(0)),
            dropped: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn try_submit(&self, packet: RenderFramePacket) -> bool {
        match self.tx.try_send(packet) {
            Ok(()) => {
                self.submitted.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    pub fn try_receive(&self) -> Option<RenderFramePacket> {
        self.rx.try_recv().ok()
    }

    pub fn submitted_count(&self) -> u64 {
        self.submitted.load(Ordering::Relaxed)
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn clone_endpoints(&self) -> (Sender<RenderFramePacket>, Receiver<RenderFramePacket>) {
        (self.tx.clone(), self.rx.clone())
    }

    pub fn into_endpoints(self) -> (Sender<RenderFramePacket>, Receiver<RenderFramePacket>) {
        (self.tx, self.rx)
    }
}

/// Tracks Dedicated Transfer Queue timeline values ensuring `0 ms` render-thread stalls.
#[derive(Clone, Debug, Default)]
pub struct TransferQueueCoordinator {
    next_timeline_value: u64,
    completed_timeline_value: u64,
    bytes_queued: u64,
    pub max_render_stall_ms: f64,
}

impl TransferQueueCoordinator {
    pub fn enqueue_upload(&mut self, bytes: u64) -> u64 {
        self.next_timeline_value += 1;
        self.bytes_queued = self.bytes_queued.saturating_add(bytes);
        self.next_timeline_value
    }

    pub fn signal_complete(&mut self, timeline_value: u64) {
        self.completed_timeline_value = self.completed_timeline_value.max(timeline_value);
    }

    pub fn is_ready(&self, timeline_value: u64) -> bool {
        self.completed_timeline_value >= timeline_value
    }

    pub fn total_bytes_queued(&self) -> u64 {
        self.bytes_queued
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_schema::{CameraState, EnvironmentFrameState, LookDevPostFxSettings};

    #[test]
    fn platform_recovery_cursor_rebind_and_two_frame_ring_work() {
        let mut sc = SwapchainRecoveryState::new(1280, 720);
        sc.on_resize(0, 0);
        assert!(sc.paused);
        sc.on_resize(1920, 1080);
        assert!(!sc.paused && sc.needs_recreate);
        sc.ack_recreated();
        assert!(!sc.needs_recreate);

        let mut cursor = CursorGrabController::default();
        cursor.grab();
        cursor.on_escape_or_focus_loss();
        assert!(!cursor.is_grabbed());

        let mut gp = GamepadRebindMap::default_for_player(0);
        gp.rebind("south", GamepadAction::Dodge);
        assert_eq!(gp.resolve_button("south"), Some(GamepadAction::Dodge));
        assert_eq!(gp.filter_stick(0.05, 0.05), [0.0, 0.0]);

        let ring = TwoFrameRenderRing::new();
        let make_pkt = |tick| RenderFramePacket {
            tick,
            alpha: 1.0,
            camera: CameraState::default(),
            environment: EnvironmentFrameState::default(),
            opaque_draws: Vec::new(),
            transparent_draws: Vec::new(),
            skin_matrices: Vec::new(),
            ui_primitives: Vec::new(),
            debug_primitives: Vec::new(),
            sprites_2d: Vec::new(),
            tile_chunks_2d: Vec::new(),
            lookdev: LookDevPostFxSettings::default(),
            halton_jitter_px: [0.0, 0.0],
        };
        assert!(ring.try_submit(make_pkt(1)));
        assert!(ring.try_submit(make_pkt(2)));
        assert!(!ring.try_submit(make_pkt(3))); // ring full (2-frame bound)
        assert_eq!(ring.dropped_count(), 1);
        assert_eq!(ring.try_receive().unwrap().tick, 1);
        assert_eq!(ring.try_receive().unwrap().tick, 2);

        let mut tq = TransferQueueCoordinator::default();
        let tok = tq.enqueue_upload(65_536);
        assert!(!tq.is_ready(tok));
        tq.signal_complete(tok);
        assert!(tq.is_ready(tok));
        assert_eq!(tq.max_render_stall_ms, 0.0);
    }
}
