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
    E,
    P,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    BracketLeft,
    BracketRight,
    Space,
    ShiftLeft,
    ShiftRight,
    ControlLeft,
    Escape,
    Backquote,
    Tab,
    M,
    Enter,
    Backspace,
    F1,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    AltLeft,
    AltRight,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    Key { key: RuntimeKey, pressed: bool },
    TextInput { ch: char },
    FocusChanged { focused: bool },
    MouseDelta { dx: f32, dy: f32 },
    MouseButton { button: u8, pressed: bool },
    CursorMoved { x: f32, y: f32 },
    Resized { width: u32, height: u32 },
}

pub(crate) fn map_keycode(code: winit::keyboard::KeyCode) -> Option<RuntimeKey> {
    use winit::keyboard::KeyCode;
    match code {
        KeyCode::KeyW => Some(RuntimeKey::W),
        KeyCode::KeyA => Some(RuntimeKey::A),
        KeyCode::KeyS => Some(RuntimeKey::S),
        KeyCode::KeyD => Some(RuntimeKey::D),
        KeyCode::ArrowUp => Some(RuntimeKey::Up),
        KeyCode::ArrowDown => Some(RuntimeKey::Down),
        KeyCode::ArrowLeft => Some(RuntimeKey::Left),
        KeyCode::ArrowRight => Some(RuntimeKey::Right),
        KeyCode::KeyJ => Some(RuntimeKey::J),
        KeyCode::KeyK => Some(RuntimeKey::K),
        KeyCode::KeyL => Some(RuntimeKey::L),
        KeyCode::KeyU => Some(RuntimeKey::U),
        KeyCode::KeyR => Some(RuntimeKey::R),
        KeyCode::KeyQ => Some(RuntimeKey::Q),
        KeyCode::KeyE => Some(RuntimeKey::E),
        KeyCode::KeyP => Some(RuntimeKey::P),
        KeyCode::Digit1 => Some(RuntimeKey::Digit1),
        KeyCode::Digit2 => Some(RuntimeKey::Digit2),
        KeyCode::Digit3 => Some(RuntimeKey::Digit3),
        KeyCode::Digit4 => Some(RuntimeKey::Digit4),
        KeyCode::Digit5 => Some(RuntimeKey::Digit5),
        KeyCode::Digit6 => Some(RuntimeKey::Digit6),
        KeyCode::BracketLeft => Some(RuntimeKey::BracketLeft),
        KeyCode::BracketRight => Some(RuntimeKey::BracketRight),
        KeyCode::KeyM => Some(RuntimeKey::M),
        KeyCode::Space => Some(RuntimeKey::Space),
        KeyCode::ShiftLeft => Some(RuntimeKey::ShiftLeft),
        KeyCode::ShiftRight => Some(RuntimeKey::ShiftRight),
        KeyCode::ControlLeft => Some(RuntimeKey::ControlLeft),
        KeyCode::Escape => Some(RuntimeKey::Escape),
        KeyCode::Backquote => Some(RuntimeKey::Backquote),
        KeyCode::Tab => Some(RuntimeKey::Tab),
        KeyCode::Enter => Some(RuntimeKey::Enter),
        KeyCode::Backspace => Some(RuntimeKey::Backspace),
        KeyCode::F1 => Some(RuntimeKey::F1),
        KeyCode::F3 => Some(RuntimeKey::F3),
        KeyCode::F4 => Some(RuntimeKey::F4),
        KeyCode::F5 => Some(RuntimeKey::F5),
        KeyCode::F6 => Some(RuntimeKey::F6),
        KeyCode::F7 => Some(RuntimeKey::F7),
        KeyCode::F8 => Some(RuntimeKey::F8),
        KeyCode::F9 => Some(RuntimeKey::F9),
        KeyCode::F10 => Some(RuntimeKey::F10),
        KeyCode::F11 => Some(RuntimeKey::F11),
        KeyCode::F12 => Some(RuntimeKey::F12),
        KeyCode::AltLeft => Some(RuntimeKey::AltLeft),
        KeyCode::AltRight => Some(RuntimeKey::AltRight),
        _ => None,
    }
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
    pub display: crate::display::DisplayConfig,
    pub ignore_os_input: bool,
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
            .field("ignore_os_input", &self.ignore_os_input)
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
            display: crate::display::DisplayConfig::default(),
            ignore_os_input: false,
        }
    }
}

/// Application callback trait driving both headless and windowed engine loops.
pub trait RuntimeApp {
    fn on_init(&mut self, renderer: &mut VkRenderer) -> Result<(), RuntimeError>;
    fn on_input(&mut self, _event: InputEvent, _shutdown: &ShutdownController) {}
    fn on_hot_reload(&mut self, _event: &HotReloadEvent, _renderer: &mut VkRenderer) {}
    fn on_fixed_tick(&mut self, dt_sec: f32, aspect: f32, shutdown: &ShutdownController);
    fn on_pre_render(&mut self, _renderer: &mut VkRenderer) {}
    fn on_resize(&mut self, _width: u32, _height: u32) {}
    fn extract_frame(&self, alpha: f32) -> RenderFramePacket;
    fn on_frame_rendered(&mut self, _offscreen: Option<OffscreenFrameResult>) {}
    fn on_shutdown(&mut self, _summary: &RunSummary) {}
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_summary(
    mode: RunMode,
    device_name: String,
    shutdown_reason: crate::shutdown::ShutdownReason,
    total_frames: u64,
    total_ticks: u64,
    elapsed_sec: f64,
    gpu_ms_sum: f64,
    validation_errors: u32,
    validation_warnings: u32,
    lifecycle_trace: Vec<crate::shutdown::LifecyclePhase>,
) -> RunSummary {
    let avg_fps = if elapsed_sec > 0.0 {
        total_frames as f64 / elapsed_sec
    } else {
        0.0
    };
    let avg_gpu_ms = if total_frames > 0 {
        gpu_ms_sum / total_frames as f64
    } else {
        0.0
    };
    RunSummary {
        mode,
        device_name,
        shutdown_reason,
        total_frames,
        total_ticks,
        elapsed_sec,
        avg_fps,
        avg_gpu_ms,
        validation_errors,
        validation_warnings,
        lifecycle_trace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_keycode_covers_fly_cam_and_both_shifts() {
        use winit::keyboard::KeyCode;
        assert_eq!(map_keycode(KeyCode::KeyW), Some(RuntimeKey::W));
        assert_eq!(map_keycode(KeyCode::KeyA), Some(RuntimeKey::A));
        assert_eq!(map_keycode(KeyCode::KeyS), Some(RuntimeKey::S));
        assert_eq!(map_keycode(KeyCode::KeyD), Some(RuntimeKey::D));
        assert_eq!(map_keycode(KeyCode::KeyQ), Some(RuntimeKey::Q));
        assert_eq!(map_keycode(KeyCode::KeyE), Some(RuntimeKey::E));
        assert_eq!(map_keycode(KeyCode::ShiftLeft), Some(RuntimeKey::ShiftLeft));
        assert_eq!(
            map_keycode(KeyCode::ShiftRight),
            Some(RuntimeKey::ShiftRight)
        );
    }

    #[test]
    fn loop_config_defaults_allow_os_input() {
        assert!(!LoopConfig::default().ignore_os_input);
    }
}
