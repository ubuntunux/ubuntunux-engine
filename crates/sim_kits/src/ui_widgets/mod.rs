//! Componentized StoneAge-parity UI widgets (`ScrollView`, `TabBar`, `PopupModal`,
//! `DropdownComboBox`, `Slider`, `ToggleSwitch`, `StatusBar`, `TextBox`, `Tooltip`/`ToastQueue`,
//! `RadialWheel`, and `DeferredUiCommand`).
//!
//! Pure CPU / zero GPU / zero IO / `unsafe_code = "forbid"`.

pub mod containers;
pub mod controls;

pub use containers::{ConfirmDialog, PopupModal, ScrollView, ScrollbarDrag, TabBar, TabContainer};
pub use controls::{
    DropdownComboBox, RadialWheel, Slider, StatusBar, TextBox, ToastEntry, ToastQueue,
    ToggleSwitch, Tooltip,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Visual theme tokens shared by componentized UI widgets.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiWidgetTheme {
    pub bg_panel: [f32; 4],
    pub bg_header: [f32; 4],
    pub bg_control: [f32; 4],
    pub accent: [f32; 4],
    pub accent_hover: [f32; 4],
    pub text_primary: [f32; 4],
    pub text_muted: [f32; 4],
    pub backdrop_dim: [f32; 4],
    pub corner_radius_px: f32,
    pub border_width_px: f32,
}

impl Default for UiWidgetTheme {
    fn default() -> Self {
        Self {
            bg_panel: [0.09, 0.11, 0.14, 0.92],
            bg_header: [0.13, 0.16, 0.21, 0.96],
            bg_control: [0.18, 0.21, 0.27, 0.95],
            accent: [0.88, 0.68, 0.26, 1.0],
            accent_hover: [0.96, 0.78, 0.36, 1.0],
            text_primary: [0.94, 0.95, 0.97, 1.0],
            text_muted: [0.64, 0.69, 0.76, 1.0],
            backdrop_dim: [0.0, 0.0, 0.0, 0.52],
            corner_radius_px: 8.0,
            border_width_px: 1.5,
        }
    }
}

/// GPU-ready styled UI quad matching `shaders/slang/passes/ui_component.slang`.
/// `mode`: 0=solid, 1=textured, 2=font, 3=9-slice.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiStyledQuad {
    pub rect_xywh: [f32; 4],
    pub clip_rect_xyxy: [f32; 4],
    pub slice_border_lrtb: [f32; 4],
    pub uv_rect: [f32; 4],
    pub color_rgba: [f32; 4],
    pub corner_radius_px: f32,
    pub border_width_px: f32,
    pub mode: u32,
    pub layer: i32,
}

impl UiStyledQuad {
    pub fn solid(
        rect_xywh: [f32; 4],
        color_rgba: [f32; 4],
        corner_radius_px: f32,
        layer: i32,
    ) -> Self {
        Self {
            rect_xywh,
            clip_rect_xyxy: [0.0, 0.0, 0.0, 0.0],
            slice_border_lrtb: [0.0; 4],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color_rgba,
            corner_radius_px,
            border_width_px: 0.0,
            mode: 0,
            layer,
        }
    }

    pub fn bordered(
        rect_xywh: [f32; 4],
        clip_rect_xyxy: [f32; 4],
        color_rgba: [f32; 4],
        corner_radius_px: f32,
        border_width_px: f32,
        layer: i32,
    ) -> Self {
        Self {
            rect_xywh,
            clip_rect_xyxy,
            slice_border_lrtb: [0.0; 4],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color_rgba,
            corner_radius_px,
            border_width_px,
            mode: 0,
            layer,
        }
    }
}

/// Deferred UI mutation emitted during traversal/input and applied safely post-frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum DeferredUiCommand {
    OpenModal { id: String },
    CloseModal { id: String },
    SwitchTab { container_id: String, index: usize },
    SetScroll { view_id: String, offset_y: f32 },
    SetSlider { id: String, value: f32 },
    SetToggle { id: String, value: bool },
    SetDropdown { id: String, index: usize },
    SubmitText { id: String, text: String },
    ConfirmAction { dialog_id: String, accepted: bool },
    ShowToast { message: String, duration_sec: f32 },
}

pub(crate) fn point_in_rect(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_tab_popup_and_controls_behave_deterministically() {
        let mut sv = ScrollView::new("settings_scroll", [100.0, 100.0, 320.0, 200.0], 500.0);
        sv.on_wheel(-120.0);
        assert!(sv.offset_y() > 0.0);
        sv.on_wheel(-10_000.0);
        assert!((sv.offset_y() - 300.0).abs() < 1e-4);
        assert!(sv.emit_quads(&UiWidgetTheme::default(), 10).len() >= 3);

        let mut tabs = TabContainer::new("gfx_tabs", vec!["Graphics", "Sky", "Audio"]);
        assert_eq!(tabs.active_index(), 0);
        tabs.select(2);
        assert_eq!(tabs.active_index(), 2);
        tabs.select(99);
        assert_eq!(tabs.active_index(), 2);

        let mut modal = PopupModal::new("options_modal", "Settings", [200.0, 100.0, 640.0, 480.0]);
        assert!(!modal.is_open());
        modal.open();
        assert!(modal.captures_input(50.0, 50.0));
        assert!(modal.on_escape());
        assert!(!modal.is_open());

        let mut dd = DropdownComboBox::new("tonemap", vec!["AgX Punchy", "ACES Filmic"], 0);
        dd.toggle();
        assert!(dd.is_expanded());
        assert!(dd.select_index(1));
        assert_eq!(dd.selected_label(), Some("ACES Filmic"));
        assert!(!dd.is_expanded());

        let mut slider = Slider::new("exposure", 0.2, 2.0, 0.9);
        slider.set_from_pointer_x(100.0, [100.0, 0.0, 200.0, 20.0]);
        assert!((slider.value() - 0.2).abs() < 1e-4);
        slider.set_from_pointer_x(300.0, [100.0, 0.0, 200.0, 20.0]);
        assert!((slider.value() - 2.0).abs() < 1e-4);

        let mut tog = ToggleSwitch::new("clouds", true);
        assert!(!tog.toggle());

        let mut tb = TextBox::new("seed", "2026");
        tb.push_char('7');
        assert_eq!(tb.text(), "20267");
        tb.backspace();
        assert_eq!(tb.text(), "2026");

        let mut toasts = ToastQueue::default();
        toasts.push("Eclipse Started", 2.0);
        assert_eq!(toasts.active().len(), 1);
        toasts.tick(2.5);
        assert!(toasts.active().is_empty());

        let mut wheel = RadialWheel::new(vec!["Slash", "Guard", "Heal", "Roll"]);
        wheel.open(400.0, 300.0);
        assert_eq!(wheel.update_pointer(400.0, 200.0), Some(0));
    }
}
