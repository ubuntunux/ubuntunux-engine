use crate::bridge::HotReloadBridge;
use crate::shutdown::{RunMode, RunSummary, ShutdownController};
use core_schema::{HotReloadEvent, RenderFramePacket};
use engine_render::{OffscreenFrameResult, RenderError, RendererConfig, VkRenderer};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("renderer error: {0}")]
    Render(#[from] RenderError),
    #[error("window/event-loop error: {0}")]
    Window(String),
    #[error("application error: {0}")]
    App(String),
}

/// Platform-agnostic keyboard inputs delivered to [`RuntimeApp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RuntimeKey {
    W,
    A,
    S,
    D,
    Up,
    Down,
    Left,
    Right,
    J,
    K,
    L,
    U,
    R,
    Q,
    Space,
    ShiftLeft,
    ControlLeft,
    Escape,
    F12,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    Key { key: RuntimeKey, pressed: bool },
    FocusChanged { focused: bool },
    MouseDelta { dx: f32, dy: f32 },
    MouseButton { button: u8, pressed: bool },
    CursorMoved { x: f32, y: f32 },
}

/// Threading model for `run_engine_loop` (`Phase 9-C`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExecutionThreadingMode {
    #[default]
    DeterministicLockstep,
    PipelinedTwoFrameRing,
}

/// Startup configuration for [`crate::run_engine_loop`].
#[derive(Clone)]
pub struct LoopConfig {
    pub title: String,
    pub mode: RunMode,
    pub threading_mode: ExecutionThreadingMode,
    pub renderer: RendererConfig,
    pub fixed_dt_sec: f64,
    pub max_fixed_steps_per_frame: u32,
    pub max_frames: Option<u64>,
    pub max_ticks: Option<u64>,
    pub max_duration_sec: Option<f64>,
    pub install_signal_handler: bool,
    pub hot_reload_bridge: Option<HotReloadBridge>,
}

impl std::fmt::Debug for LoopConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoopConfig")
            .field("title", &self.title)
            .field("mode", &self.mode)
            .field("fixed_dt_sec", &self.fixed_dt_sec)
            .field("max_frames", &self.max_frames)
            .field("max_ticks", &self.max_ticks)
            .field("has_hot_reload_bridge", &self.hot_reload_bridge.is_some())
            .finish()
    }
}

impl Default for LoopConfig {
    fn default() -> Self {
        Self {
            title: "ubuntunux-engine".to_owned(),
            mode: RunMode::Headless,
            threading_mode: ExecutionThreadingMode::DeterministicLockstep,
            renderer: RendererConfig::default(),
            fixed_dt_sec: 1.0 / 60.0,
            max_fixed_steps_per_frame: 5,
            max_frames: None,
            max_ticks: None,
            max_duration_sec: None,
            install_signal_handler: true,
            hot_reload_bridge: None,
        }
    }
}

/// Application callback trait driving both headless and windowed engine loops.
pub trait RuntimeApp {
    fn on_init(&mut self, renderer: &mut VkRenderer) -> Result<(), RuntimeError>;
    fn on_input(&mut self, _event: InputEvent, _shutdown: &ShutdownController) {}
    fn on_hot_reload(&mut self, _event: &HotReloadEvent, _renderer: &mut VkRenderer) {}
    fn on_fixed_tick(&mut self, dt_sec: f32, aspect: f32, shutdown: &ShutdownController);
    fn extract_frame(&self, alpha: f32) -> RenderFramePacket;
    fn on_frame_rendered(&mut self, _offscreen: Option<OffscreenFrameResult>) {}
    fn on_shutdown(&mut self, _summary: &RunSummary) {}
}
