use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// Explicit runtime lifecycle state machine for clean startup and teardown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifecyclePhase {
    Initializing,
    Running,
    Draining,
    ShuttingDown,
    Terminated,
}

/// Reason why the engine execution loop terminated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ShutdownReason {
    WindowClosed,
    UserEscape,
    SignalInterrupt,
    MaxTicksReached,
    MaxFramesReached,
    MaxDurationReached,
    AppRequested { detail: String },
    FatalError { detail: String },
}

#[derive(Default)]
struct ShutdownInner {
    requested: AtomicBool,
    reason: Mutex<Option<ShutdownReason>>,
}

static SIGNAL_LISTENERS: OnceLock<Mutex<Vec<Weak<ShutdownInner>>>> = OnceLock::new();
static SIGNAL_HANDLER_INSTALLED: OnceLock<()> = OnceLock::new();

fn notify_all_listeners() {
    let Some(listeners) = SIGNAL_LISTENERS.get() else {
        return;
    };
    let Ok(mut list) = listeners.lock() else {
        return;
    };
    list.retain(|weak| {
        if let Some(inner) = weak.upgrade() {
            if let Ok(mut guard) = inner.reason.lock()
                && guard.is_none()
            {
                *guard = Some(ShutdownReason::SignalInterrupt);
            }
            inner.requested.store(true, Ordering::Release);
            true
        } else {
            false
        }
    });
}

/// Thread-safe, idempotent shutdown coordinator (`first reason wins`).
#[derive(Clone, Debug, Default)]
pub struct ShutdownController {
    inner: Arc<ShutdownInner>,
}

impl std::fmt::Debug for ShutdownInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShutdownInner")
            .field("requested", &self.requested.load(Ordering::Relaxed))
            .finish()
    }
}

impl ShutdownController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests shutdown. Only the first reason is recorded; subsequent calls are no-ops.
    pub fn request(&self, reason: ShutdownReason) {
        if let Ok(mut guard) = self.inner.reason.lock()
            && guard.is_none()
        {
            *guard = Some(reason);
        }
        self.inner.requested.store(true, Ordering::Release);
    }

    pub fn is_requested(&self) -> bool {
        self.inner.requested.load(Ordering::Acquire)
    }

    pub fn reason(&self) -> Option<ShutdownReason> {
        self.inner.reason.lock().ok().and_then(|g| g.clone())
    }

    /// Registers this controller with a single process-wide `SIGINT`/`SIGTERM` handler.
    ///
    /// Safe to invoke multiple times across tests or sequential runs.
    pub fn install_os_signal_handler(&self) {
        let listeners = SIGNAL_LISTENERS.get_or_init(|| Mutex::new(Vec::new()));
        if let Ok(mut list) = listeners.lock() {
            list.push(Arc::downgrade(&self.inner));
        }
        SIGNAL_HANDLER_INSTALLED.get_or_init(|| {
            let _ = ctrlc::set_handler(notify_all_listeners);
        });
    }
}

/// Runtime execution mode (`Windowed` uses `winit` + swapchain; `Headless` uses offscreen Vulkan).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    Windowed,
    Headless,
}

/// Structured execution summary returned after clean shutdown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RunSummary {
    pub mode: RunMode,
    pub device_name: String,
    pub shutdown_reason: ShutdownReason,
    pub total_frames: u64,
    pub total_ticks: u64,
    pub elapsed_sec: f64,
    pub avg_fps: f64,
    pub avg_gpu_ms: f64,
    pub validation_errors: u32,
    pub validation_warnings: u32,
    pub lifecycle_trace: Vec<LifecyclePhase>,
}
