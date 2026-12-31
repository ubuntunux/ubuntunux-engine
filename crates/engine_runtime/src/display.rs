//! Main-monitor auto-detection, Borderless Fullscreen window mode, and live toggle helpers.
//!
//! Strictly `unsafe_code = "forbid"`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::{MonitorHandle, VideoModeHandle};
use winit::window::{Fullscreen, Window, WindowAttributes};

/// Window presentation mode defaulting to `FullScreenBorderless`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    FullScreenBorderless,
    FullScreenExclusive,
    Windowed,
    #[serde(other)]
    Unknown,
}

impl WindowMode {
    pub fn from_cli_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "borderless" | "fullscreen_borderless" | "full_screen_borderless" => {
                Some(Self::FullScreenBorderless)
            }
            "fullscreen" | "exclusive" | "fullscreen_exclusive" | "full_screen_exclusive" => {
                Some(Self::FullScreenExclusive)
            }
            "windowed" | "window" => Some(Self::Windowed),
            _ => None,
        }
    }

    pub fn effective(self) -> Self {
        match self {
            Self::Unknown => Self::FullScreenBorderless,
            other => other,
        }
    }
}

/// Display configuration shared by `LoopConfig` and `UserOptionsConfig`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct DisplayConfig {
    pub window_mode: WindowMode,
    pub monitor_index: Option<usize>,
    pub windowed_width: u32,
    pub windowed_height: u32,
    pub vsync: bool,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            window_mode: WindowMode::FullScreenBorderless,
            monitor_index: None,
            windowed_width: 1920,
            windowed_height: 1080,
            vsync: false,
        }
    }
}

/// Pure testable snapshot of a connected display monitor.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorDesc {
    pub name: String,
    pub pos: (i32, i32),
    pub size: (u32, u32),
    pub scale_factor: f64,
    pub is_primary: bool,
}

/// Removes duplicate monitor entries reported by some X11/Wayland multi-head drivers.
pub fn dedup_monitors(monitors: &[MonitorDesc]) -> Vec<MonitorDesc> {
    let mut out: Vec<MonitorDesc> = Vec::with_capacity(monitors.len());
    for m in monitors {
        let dup = out
            .iter()
            .any(|e| e.name == m.name && e.pos == m.pos && e.size == m.size);
        if !dup {
            out.push(m.clone());
        }
    }
    out
}

/// Selects the target monitor index: explicit index -> `is_primary` -> `(0, 0)` origin -> first.
pub fn resolve_primary_monitor(monitors: &[MonitorDesc], override_index: Option<usize>) -> usize {
    if monitors.is_empty() {
        return 0;
    }
    if let Some(idx) = override_index
        && idx < monitors.len()
    {
        return idx;
    }
    if let Some(idx) = monitors.iter().position(|m| m.is_primary) {
        return idx;
    }
    if let Some(idx) = monitors.iter().position(|m| m.pos == (0, 0)) {
        return idx;
    }
    0
}

/// Computes the top-left position centering a window on `monitor`.
pub fn compute_centered_window_pos(monitor: &MonitorDesc, win_w: u32, win_h: u32) -> (i32, i32) {
    let dx = ((monitor.size.0 as i64 - win_w as i64) / 2).max(0) as i32;
    let dy = ((monitor.size.1 as i64 - win_h as i64) / 2).max(0) as i32;
    (monitor.pos.0 + dx, monitor.pos.1 + dy)
}

/// Picks the highest-resolution / highest-refresh video mode matching the monitor size.
pub fn find_best_video_mode(
    monitor: &MonitorHandle,
    target_w: u32,
    target_h: u32,
) -> Option<VideoModeHandle> {
    let modes: Vec<VideoModeHandle> = monitor.video_modes().collect();
    if modes.is_empty() {
        return None;
    }
    modes.into_iter().max_by_key(|m| {
        let sz = m.size();
        let exact = u8::from(sz.width == target_w && sz.height == target_h);
        let area = u64::from(sz.width) * u64::from(sz.height);
        (exact, area, m.refresh_rate_millihertz(), m.bit_depth())
    })
}

fn is_wayland_session() -> bool {
    std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
}

fn monitor_desc_from_handle(h: &MonitorHandle, primary_pos: Option<(i32, i32)>) -> MonitorDesc {
    let p = h.position();
    let s = h.size();
    let name = h.name().unwrap_or_else(|| "Monitor".to_owned());
    let is_primary = primary_pos.is_some_and(|pp| pp == (p.x, p.y));
    MonitorDesc {
        name,
        pos: (p.x, p.y),
        size: (s.width, s.height),
        scale_factor: h.scale_factor(),
        is_primary,
    }
}

pub fn pick_winit_monitor(
    event_loop: &ActiveEventLoop,
    override_index: Option<usize>,
) -> Option<MonitorHandle> {
    let handles: Vec<MonitorHandle> = event_loop.available_monitors().collect();
    if handles.is_empty() {
        return event_loop.primary_monitor();
    }
    let primary_pos = event_loop
        .primary_monitor()
        .map(|m| (m.position().x, m.position().y));
    let descs: Vec<MonitorDesc> = handles
        .iter()
        .map(|h| monitor_desc_from_handle(h, primary_pos))
        .collect();
    let deduped = dedup_monitors(&descs);
    let idx = resolve_primary_monitor(&deduped, override_index);
    let chosen = &deduped[idx];
    handles
        .into_iter()
        .find(|h| {
            h.position().x == chosen.pos.0
                && h.position().y == chosen.pos.1
                && h.size().width == chosen.size.0
                && h.size().height == chosen.size.1
        })
        .or_else(|| event_loop.primary_monitor())
}

/// Applies initial `WindowAttributes` for `display` before window creation.
pub fn configure_window_attributes(
    title: String,
    event_loop: &ActiveEventLoop,
    display: &DisplayConfig,
) -> WindowAttributes {
    let monitor = pick_winit_monitor(event_loop, display.monitor_index);
    let attrs = WindowAttributes::default().with_title(title);
    match display.window_mode.effective() {
        WindowMode::FullScreenBorderless => {
            let fs = Fullscreen::Borderless(monitor);
            attrs.with_decorations(false).with_fullscreen(Some(fs))
        }
        WindowMode::FullScreenExclusive => {
            if let Some(m) = monitor {
                let sz = m.size();
                if let Some(mode) = find_best_video_mode(&m, sz.width, sz.height) {
                    attrs
                        .with_decorations(false)
                        .with_fullscreen(Some(Fullscreen::Exclusive(mode)))
                } else {
                    attrs
                        .with_decorations(false)
                        .with_fullscreen(Some(Fullscreen::Borderless(Some(m))))
                }
            } else {
                attrs
                    .with_decorations(false)
                    .with_fullscreen(Some(Fullscreen::Borderless(None)))
            }
        }
        WindowMode::Windowed | WindowMode::Unknown => {
            let (w, h) = (
                display.windowed_width.max(640),
                display.windowed_height.max(360),
            );
            let mut a = attrs
                .with_decorations(true)
                .with_inner_size(LogicalSize::new(f64::from(w), f64::from(h)));
            if !is_wayland_session()
                && let Some(m) = monitor
            {
                let desc = monitor_desc_from_handle(&m, None);
                let (px, py) = compute_centered_window_pos(&desc, w, h);
                a = a.with_position(PhysicalPosition::new(px, py));
            }
            a
        }
    }
}

/// Re-applies fullscreen or windowed state post-creation (fixes X11 WM ignore quirks).
pub fn apply_window_mode(window: &Window, event_loop: &ActiveEventLoop, display: &DisplayConfig) {
    let monitor = pick_winit_monitor(event_loop, display.monitor_index);
    match display.window_mode.effective() {
        WindowMode::FullScreenBorderless => {
            window.set_decorations(false);
            window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
        }
        WindowMode::FullScreenExclusive => {
            window.set_decorations(false);
            if let Some(m) = monitor {
                let sz = m.size();
                if let Some(mode) = find_best_video_mode(&m, sz.width, sz.height) {
                    window.set_fullscreen(Some(Fullscreen::Exclusive(mode)));
                } else {
                    window.set_fullscreen(Some(Fullscreen::Borderless(Some(m))));
                }
            } else {
                window.set_fullscreen(Some(Fullscreen::Borderless(None)));
            }
        }
        WindowMode::Windowed | WindowMode::Unknown => {
            window.set_fullscreen(None);
            window.set_decorations(true);
            let (w, h) = (
                display.windowed_width.max(640),
                display.windowed_height.max(360),
            );
            let _ = window.request_inner_size(PhysicalSize::new(w, h));
            if !is_wayland_session()
                && let Some(m) = monitor
            {
                let desc = monitor_desc_from_handle(&m, None);
                let (px, py) = compute_centered_window_pos(&desc, w, h);
                window.set_outer_position(PhysicalPosition::new(px, py));
            }
        }
    }
}

/// Toggles between `FullScreenBorderless` and `Windowed` (`Alt+Enter` / `F11`).
pub fn toggle_borderless_windowed(
    window: &Window,
    event_loop: &ActiveEventLoop,
    display: &mut DisplayConfig,
) {
    display.window_mode = next_toggled_window_mode(display.window_mode);
    apply_window_mode(window, event_loop, display);
}

pub fn next_toggled_window_mode(current: WindowMode) -> WindowMode {
    match current.effective() {
        WindowMode::Windowed => WindowMode::FullScreenBorderless,
        WindowMode::FullScreenBorderless
        | WindowMode::FullScreenExclusive
        | WindowMode::Unknown => WindowMode::Windowed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_and_resolve_primary_monitor_fallback_chain() {
        let raw = vec![
            MonitorDesc {
                name: "DP-1".to_owned(),
                pos: (1920, 0),
                size: (2560, 1440),
                scale_factor: 1.0,
                is_primary: false,
            },
            MonitorDesc {
                name: "DP-1".to_owned(),
                pos: (1920, 0),
                size: (2560, 1440),
                scale_factor: 1.0,
                is_primary: false,
            },
            MonitorDesc {
                name: "DP-2".to_owned(),
                pos: (0, 0),
                size: (1920, 1080),
                scale_factor: 1.0,
                is_primary: true,
            },
        ];
        let dedup = dedup_monitors(&raw);
        assert_eq!(dedup.len(), 2);
        assert_eq!(resolve_primary_monitor(&dedup, None), 1);
        assert_eq!(resolve_primary_monitor(&dedup, Some(0)), 0);
        assert_eq!(resolve_primary_monitor(&dedup, Some(99)), 1);

        let no_primary = vec![dedup[0].clone(), {
            let mut m = dedup[1].clone();
            m.is_primary = false;
            m
        }];
        assert_eq!(resolve_primary_monitor(&no_primary, None), 1);

        let no_origin = vec![MonitorDesc {
            name: "HDMI-1".to_owned(),
            pos: (100, 50),
            size: (1920, 1080),
            scale_factor: 1.0,
            is_primary: false,
        }];
        assert_eq!(resolve_primary_monitor(&no_origin, None), 0);
    }

    #[test]
    fn centered_window_and_toggle_work() {
        let m = MonitorDesc {
            name: "Primary".to_owned(),
            pos: (100, 200),
            size: (2560, 1440),
            scale_factor: 1.0,
            is_primary: true,
        };
        assert_eq!(compute_centered_window_pos(&m, 1920, 1080), (420, 380));
        assert_eq!(
            DisplayConfig::default().window_mode,
            WindowMode::FullScreenBorderless
        );
        assert_eq!(
            next_toggled_window_mode(WindowMode::FullScreenBorderless),
            WindowMode::Windowed
        );
        assert_eq!(
            next_toggled_window_mode(WindowMode::Windowed),
            WindowMode::FullScreenBorderless
        );
    }
}
