use core_ids::AssetGuid;
use core_math::Vec3;
use core_schema::{AssetIoError, VirtualAssetIo};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};

/// Camera position, view direction, and velocity used by the `L2` predictive cone queue (`ADR-010`).
#[derive(Clone, Copy, Debug)]
pub struct CameraMotionCone {
    pub position: Vec3,
    pub forward: Vec3,
    pub velocity: Vec3,
    pub fov_rad: f32,
}

impl Default for CameraMotionCone {
    fn default() -> Self {
        Self {
            position: Vec3::zeros(),
            forward: Vec3::new(0.0, 0.0, 1.0),
            velocity: Vec3::zeros(),
            fov_rad: 60.0_f32.to_radians(),
        }
    }
}

/// Built-in lightweight placeholder category returned immediately prior to streaming completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceholderKind {
    Texture1x1Rgba,
    UnitProxyMesh,
    SilentAudio,
    EmptyData,
}

impl PlaceholderKind {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Texture1x1Rgba => &[255, 0, 255, 255],
            Self::UnitProxyMesh => b"UNIT_PROXY_MESH",
            Self::SilentAudio => &[0u8; 4],
            Self::EmptyData => b"{}",
        }
    }
}

/// Streaming load request routed through the `L2` priority queue and 4-lane pipeline.
#[derive(Clone, Debug)]
pub struct StreamRequest {
    pub guid: AssetGuid,
    pub logical_path: String,
    pub world_position: Vec3,
    pub bounding_radius: f32,
    pub epoch: u64,
    /// When true, routed to Lane 4 (`WorldCellStreamer` spatial floor) preempting cosmetic loads.
    pub is_spatial_floor: bool,
    pub placeholder_kind: PlaceholderKind,
}

/// Current contents of an asset slot inside [`AssetPlaceholderBank`].
#[derive(Clone, Debug)]
pub enum AssetSlot {
    Placeholder(PlaceholderKind),
    Ready(Arc<Vec<u8>>),
}

/// Lock-friendly placeholder store supporting instant boot and atomic `Ready` swaps.
#[derive(Default)]
pub struct AssetPlaceholderBank {
    slots: RwLock<BTreeMap<AssetGuid, AssetSlot>>,
    placeholder_hits: AtomicU64,
    swaps_completed: AtomicU64,
}

impl AssetPlaceholderBank {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_placeholder(&self, guid: AssetGuid, kind: PlaceholderKind) {
        let mut map = self.slots.write().expect("placeholder bank lock poisoned");
        map.entry(guid).or_insert(AssetSlot::Placeholder(kind));
    }

    pub fn get_or_placeholder(&self, guid: AssetGuid, fallback: PlaceholderKind) -> AssetSlot {
        let map = self.slots.read().expect("placeholder bank lock poisoned");
        match map.get(&guid) {
            Some(AssetSlot::Ready(bytes)) => AssetSlot::Ready(bytes.clone()),
            Some(AssetSlot::Placeholder(kind)) => {
                self.placeholder_hits.fetch_add(1, Ordering::Relaxed);
                AssetSlot::Placeholder(*kind)
            }
            None => {
                self.placeholder_hits.fetch_add(1, Ordering::Relaxed);
                AssetSlot::Placeholder(fallback)
            }
        }
    }

    pub fn swap_ready(&self, guid: AssetGuid, bytes: Vec<u8>) {
        let mut map = self.slots.write().expect("placeholder bank lock poisoned");
        map.insert(guid, AssetSlot::Ready(Arc::new(bytes)));
        self.swaps_completed.fetch_add(1, Ordering::Relaxed);
    }

    pub fn is_ready(&self, guid: AssetGuid) -> bool {
        matches!(
            self.slots
                .read()
                .expect("placeholder bank lock poisoned")
                .get(&guid),
            Some(AssetSlot::Ready(_))
        )
    }

    pub fn placeholder_hits(&self) -> u64 {
        self.placeholder_hits.load(Ordering::Relaxed)
    }

    pub fn swaps_completed(&self) -> u64 {
        self.swaps_completed.load(Ordering::Relaxed)
    }
}

/// `L2` priority queue scoring requests by Screen-Space Solid Angle × velocity prediction cone
/// and purging stale requests when `current_epoch` advances.
#[derive(Default)]
pub struct L2PriorityQueue {
    current_epoch: u64,
    pending: Vec<(f32, StreamRequest)>,
    cancelled_by_epoch: u64,
}

impl L2PriorityQueue {
    pub fn new(initial_epoch: u64) -> Self {
        Self {
            current_epoch: initial_epoch,
            pending: Vec::new(),
            cancelled_by_epoch: 0,
        }
    }

    pub fn current_epoch(&self) -> u64 {
        self.current_epoch
    }

    pub fn cancelled_by_epoch(&self) -> u64 {
        self.cancelled_by_epoch
    }

    pub fn advance_epoch(&mut self, new_epoch: u64) -> u64 {
        if new_epoch <= self.current_epoch {
            return 0;
        }
        self.current_epoch = new_epoch;
        let before = self.pending.len();
        self.pending
            .retain(|(_, req)| req.epoch >= self.current_epoch);
        let dropped = (before - self.pending.len()) as u64;
        self.cancelled_by_epoch += dropped;
        dropped
    }

    pub fn push(&mut self, req: StreamRequest, cone: &CameraMotionCone) -> bool {
        if req.epoch < self.current_epoch {
            self.cancelled_by_epoch += 1;
            return false;
        }
        let score = compute_priority_score(&req, cone);
        self.pending.push((score, req));
        true
    }

    pub fn reprioritize(&mut self, cone: &CameraMotionCone) {
        self.pending
            .retain(|(_, req)| req.epoch >= self.current_epoch);
        for (score, req) in &mut self.pending {
            *score = compute_priority_score(req, cone);
        }
        self.pending
            .sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    }

    pub fn pop_highest(&mut self) -> Option<(f32, StreamRequest)> {
        while let Some((score, req)) = {
            self.pending
                .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            self.pending.pop()
        } {
            if req.epoch < self.current_epoch {
                self.cancelled_by_epoch += 1;
                continue;
            }
            return Some((score, req));
        }
        None
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

fn compute_priority_score(req: &StreamRequest, cone: &CameraMotionCone) -> f32 {
    let delta = req.world_position - cone.position;
    let dist = delta.magnitude().max(0.25);
    let solid_angle = (req.bounding_radius.max(0.05) / dist).powi(2);

    let dir = delta / dist;
    let fwd = if cone.forward.magnitude_squared() > 1e-6 {
        cone.forward.normalize()
    } else {
        Vec3::new(0.0, 0.0, 1.0)
    };
    let view_align = dir.dot(&fwd).max(0.0);

    let vel_mag = cone.velocity.magnitude();
    let vel_bonus = if vel_mag > 0.1 {
        let vel_dir = cone.velocity / vel_mag;
        1.0 + 2.5 * dir.dot(&vel_dir).max(0.0)
    } else {
        1.0
    };

    let floor_mult = if req.is_spatial_floor { 10_000.0 } else { 1.0 };
    solid_angle * (0.25 + view_align) * vel_bonus * floor_mult
}

/// Telemetry counters reported by [`FourLaneLoader`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FourLaneMetrics {
    pub submitted: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled_by_epoch: u64,
    pub placeholder_hits: u64,
    pub swaps_completed: u64,
    pub bytes_transferred: u64,
    pub lane4_preemptions: u64,
}

struct ReadyPayload {
    guid: AssetGuid,
    bytes: Vec<u8>,
}

struct LoaderShared {
    epoch: AtomicU64,
    stop: AtomicBool,
    submitted: AtomicU64,
    completed: AtomicU64,
    failed: AtomicU64,
    cancelled_by_epoch: AtomicU64,
    bytes_transferred: AtomicU64,
    lane4_preemptions: AtomicU64,
    bank: Arc<AssetPlaceholderBank>,
}

/// Bounded 4-lane lock-friendly async streaming pipeline (`ADR-010`):
/// - Lane 1: NetIO / VFS read worker
/// - Lane 2: Decode / validate worker pool (bounded channel backpressure)
/// - Lane 3: Frame-budgeted atomic swap queue into [`AssetPlaceholderBank`]
/// - Lane 4: High-priority spatial floor lane preempting cosmetic requests
pub struct FourLaneLoader {
    lane1_floor_tx: Sender<StreamRequest>,
    lane1_cosmetic_tx: Sender<StreamRequest>,
    lane3_rx: Receiver<ReadyPayload>,
    shared: Arc<LoaderShared>,
    workers: Vec<JoinHandle<()>>,
}

impl FourLaneLoader {
    pub fn start(
        provider: Arc<dyn VirtualAssetIo>,
        bank: Arc<AssetPlaceholderBank>,
        bounded_decode_depth: usize,
        decode_workers: usize,
    ) -> Self {
        let depth = bounded_decode_depth.max(2);
        let worker_count = decode_workers.max(1);
        let (lane1_floor_tx, lane1_floor_rx) = unbounded::<StreamRequest>();
        let (lane1_cosmetic_tx, lane1_cosmetic_rx) = unbounded::<StreamRequest>();
        let (lane2_tx, lane2_rx) = bounded::<(StreamRequest, Vec<u8>)>(depth);
        let (lane3_tx, lane3_rx) = unbounded::<ReadyPayload>();

        let shared = Arc::new(LoaderShared {
            epoch: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            submitted: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            cancelled_by_epoch: AtomicU64::new(0),
            bytes_transferred: AtomicU64::new(0),
            lane4_preemptions: AtomicU64::new(0),
            bank,
        });

        let mut workers = Vec::with_capacity(worker_count + 1);

        // Lane 1 + Lane 4 dispatcher/reader thread: always checks Lane 4 spatial floor first.
        let s1 = shared.clone();
        let prov1 = provider;
        workers.push(thread::spawn(move || {
            loop {
                if s1.stop.load(Ordering::Acquire) {
                    break;
                }
                let next_req = if let Ok(req) = lane1_floor_rx.try_recv() {
                    if !lane1_cosmetic_rx.is_empty() {
                        s1.lane4_preemptions.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(req)
                } else {
                    match lane1_cosmetic_rx.try_recv() {
                        Ok(req) => Some(req),
                        Err(_) => {
                            thread::sleep(std::time::Duration::from_millis(1));
                            None
                        }
                    }
                };

                let Some(req) = next_req else {
                    continue;
                };
                if req.epoch < s1.epoch.load(Ordering::Acquire) {
                    s1.cancelled_by_epoch.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                match prov1.read_bytes(&req.logical_path) {
                    Ok(bytes) => {
                        if req.epoch < s1.epoch.load(Ordering::Acquire) {
                            s1.cancelled_by_epoch.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        if lane2_tx.send((req, bytes)).is_err() {
                            break;
                        }
                    }
                    Err(AssetIoError::Cancelled { .. }) => {
                        s1.cancelled_by_epoch.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(_) => {
                        s1.failed.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }));

        // Lane 2 decode/validate worker pool with bounded RAM backpressure.
        for _ in 0..worker_count {
            let s2 = shared.clone();
            let rx2 = lane2_rx.clone();
            let tx3 = lane3_tx.clone();
            workers.push(thread::spawn(move || {
                while let Ok((req, bytes)) = rx2.recv() {
                    if s2.stop.load(Ordering::Acquire) {
                        break;
                    }
                    if req.epoch < s2.epoch.load(Ordering::Acquire) {
                        s2.cancelled_by_epoch.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    if tx3
                        .send(ReadyPayload {
                            guid: req.guid,
                            bytes,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }

        Self {
            lane1_floor_tx,
            lane1_cosmetic_tx,
            lane3_rx,
            shared,
            workers,
        }
    }

    pub fn set_epoch(&self, new_epoch: u64) {
        self.shared.epoch.fetch_max(new_epoch, Ordering::AcqRel);
    }

    pub fn submit(&self, req: StreamRequest) {
        self.shared
            .bank
            .register_placeholder(req.guid, req.placeholder_kind);
        self.shared.submitted.fetch_add(1, Ordering::Relaxed);
        if req.epoch < self.shared.epoch.load(Ordering::Acquire) {
            self.shared
                .cancelled_by_epoch
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        if req.is_spatial_floor {
            let _ = self.lane1_floor_tx.send(req);
        } else {
            let _ = self.lane1_cosmetic_tx.send(req);
        }
    }

    /// Lane 3 frame-budgeted swap: promotes ready payloads into [`AssetPlaceholderBank`].
    pub fn drain_ready_within_budget(&self, max_bytes_per_frame: u64) -> usize {
        let mut transferred = 0u64;
        let mut swapped = 0usize;
        while let Ok(payload) = self.lane3_rx.try_recv() {
            let len = payload.bytes.len() as u64;
            self.shared.bank.swap_ready(payload.guid, payload.bytes);
            self.shared.completed.fetch_add(1, Ordering::Relaxed);
            self.shared
                .bytes_transferred
                .fetch_add(len, Ordering::Relaxed);
            transferred = transferred.saturating_add(len);
            swapped += 1;
            if max_bytes_per_frame > 0 && transferred >= max_bytes_per_frame {
                break;
            }
        }
        swapped
    }

    pub fn metrics(&self) -> FourLaneMetrics {
        FourLaneMetrics {
            submitted: self.shared.submitted.load(Ordering::Relaxed),
            completed: self.shared.completed.load(Ordering::Relaxed),
            failed: self.shared.failed.load(Ordering::Relaxed),
            cancelled_by_epoch: self.shared.cancelled_by_epoch.load(Ordering::Relaxed),
            placeholder_hits: self.shared.bank.placeholder_hits(),
            swaps_completed: self.shared.bank.swaps_completed(),
            bytes_transferred: self.shared.bytes_transferred.load(Ordering::Relaxed),
            lane4_preemptions: self.shared.lane4_preemptions.load(Ordering::Relaxed),
        }
    }
}

impl Drop for FourLaneLoader {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        // Replace senders with dummy closed channels by dropping them implicitly after signal.
        let (d1, _) = unbounded();
        let (d2, _) = unbounded();
        let _ = std::mem::replace(&mut self.lane1_floor_tx, d1);
        let _ = std::mem::replace(&mut self.lane1_cosmetic_tx, d2);
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}
