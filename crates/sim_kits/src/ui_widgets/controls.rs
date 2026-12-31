//! Control UI components: `DropdownComboBox`, `Slider`, `ToggleSwitch`, `StatusBar`,
//! `TextBox`, `Tooltip`, `ToastQueue`, and `RadialWheel`.

use crate::ui_widgets::{UiStyledQuad, UiWidgetTheme};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DropdownComboBox {
    pub id: String,
    pub options: Vec<String>,
    pub selected: usize,
    expanded: bool,
}

impl DropdownComboBox {
    pub fn new(id: impl Into<String>, options: Vec<&str>, selected: usize) -> Self {
        let opts: Vec<String> = options.into_iter().map(str::to_owned).collect();
        let sel = if opts.is_empty() {
            0
        } else {
            selected.min(opts.len() - 1)
        };
        Self {
            id: id.into(),
            options: opts,
            selected: sel,
            expanded: false,
        }
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    pub fn selected_label(&self) -> Option<&str> {
        self.options.get(self.selected).map(String::as_str)
    }

    pub fn select_index(&mut self, index: usize) -> bool {
        if index < self.options.len() {
            self.selected = index;
            self.expanded = false;
            true
        } else {
            false
        }
    }

    pub fn emit_quads(
        &self,
        rect_xywh: [f32; 4],
        theme: &UiWidgetTheme,
        layer: i32,
    ) -> Vec<UiStyledQuad> {
        let mut out = vec![UiStyledQuad::bordered(
            rect_xywh,
            [0.0; 4],
            theme.bg_control,
            5.0,
            1.0,
            layer,
        )];
        if self.expanded {
            for i in 0..self.options.len() {
                let col = if i == self.selected {
                    theme.accent
                } else {
                    theme.bg_panel
                };
                out.push(UiStyledQuad::bordered(
                    [
                        rect_xywh[0],
                        rect_xywh[1] + rect_xywh[3] * ((i + 1) as f32),
                        rect_xywh[2],
                        rect_xywh[3],
                    ],
                    [0.0; 4],
                    col,
                    4.0,
                    1.0,
                    layer + 10,
                ));
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Slider {
    pub id: String,
    pub min: f32,
    pub max: f32,
    value: f32,
}

impl Slider {
    pub fn new(id: impl Into<String>, min: f32, max: f32, value: f32) -> Self {
        let lo = min.min(max);
        let hi = max.max(min);
        Self {
            id: id.into(),
            min: lo,
            max: hi,
            value: value.clamp(lo, hi),
        }
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn normalized(&self) -> f32 {
        let span = (self.max - self.min).max(1e-5);
        ((self.value - self.min) / span).clamp(0.0, 1.0)
    }

    pub fn set_value(&mut self, v: f32) {
        self.value = v.clamp(self.min, self.max);
    }

    pub fn set_from_pointer_x(&mut self, x: f32, track_rect: [f32; 4]) {
        let t = ((x - track_rect[0]) / track_rect[2].max(1.0)).clamp(0.0, 1.0);
        self.set_value(self.min + t * (self.max - self.min));
    }

    pub fn emit_quads(
        &self,
        rect_xywh: [f32; 4],
        theme: &UiWidgetTheme,
        layer: i32,
    ) -> Vec<UiStyledQuad> {
        let t = self.normalized();
        let fill = [rect_xywh[0], rect_xywh[1], rect_xywh[2] * t, rect_xywh[3]];
        let knob_x = rect_xywh[0] + rect_xywh[2] * t - 6.0;
        let knob = [knob_x, rect_xywh[1] - 3.0, 12.0, rect_xywh[3] + 6.0];
        vec![
            UiStyledQuad::solid(rect_xywh, theme.bg_control, 4.0, layer),
            UiStyledQuad::solid(fill, theme.accent, 4.0, layer + 1),
            UiStyledQuad::solid(knob, theme.text_primary, 6.0, layer + 2),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToggleSwitch {
    pub id: String,
    pub enabled: bool,
}

impl ToggleSwitch {
    pub fn new(id: impl Into<String>, enabled: bool) -> Self {
        Self {
            id: id.into(),
            enabled,
        }
    }

    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        self.enabled
    }

    pub fn emit_quads(
        &self,
        rect_xywh: [f32; 4],
        theme: &UiWidgetTheme,
        layer: i32,
    ) -> Vec<UiStyledQuad> {
        let bg = if self.enabled {
            theme.accent
        } else {
            theme.bg_control
        };
        let knob_w = (rect_xywh[3] - 4.0).max(8.0);
        let kx = if self.enabled {
            rect_xywh[0] + rect_xywh[2] - knob_w - 2.0
        } else {
            rect_xywh[0] + 2.0
        };
        vec![
            UiStyledQuad::solid(rect_xywh, bg, rect_xywh[3] * 0.5, layer),
            UiStyledQuad::solid(
                [kx, rect_xywh[1] + 2.0, knob_w, knob_w],
                theme.text_primary,
                knob_w * 0.5,
                layer + 1,
            ),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StatusBar {
    pub id: String,
    pub ratio: f32,
    pub color_rgba: [f32; 4],
}

impl StatusBar {
    pub fn emit_quads(
        &self,
        rect_xywh: [f32; 4],
        theme: &UiWidgetTheme,
        layer: i32,
    ) -> Vec<UiStyledQuad> {
        let r = self.ratio.clamp(0.0, 1.0);
        vec![
            UiStyledQuad::bordered(rect_xywh, [0.0; 4], theme.bg_header, 4.0, 1.0, layer),
            UiStyledQuad::solid(
                [rect_xywh[0], rect_xywh[1], rect_xywh[2] * r, rect_xywh[3]],
                self.color_rgba,
                4.0,
                layer + 1,
            ),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TextBox {
    pub id: String,
    text: String,
    pub focused: bool,
    pub max_len: usize,
}

impl TextBox {
    pub fn new(id: impl Into<String>, initial: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: initial.into(),
            focused: false,
            max_len: 128,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn push_char(&mut self, ch: char) {
        if self.text.chars().count() < self.max_len && !ch.is_control() {
            self.text.push(ch);
        }
    }

    pub fn backspace(&mut self) {
        self.text.pop();
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Tooltip {
    pub text: String,
    pub anchor_xy: [f32; 2],
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToastEntry {
    pub message: String,
    pub remaining_sec: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToastQueue {
    entries: Vec<ToastEntry>,
}

impl ToastQueue {
    pub fn push(&mut self, message: impl Into<String>, duration_sec: f32) {
        self.entries.push(ToastEntry {
            message: message.into(),
            remaining_sec: duration_sec.max(0.1),
        });
    }

    pub fn tick(&mut self, dt_sec: f32) {
        for e in &mut self.entries {
            e.remaining_sec -= dt_sec.max(0.0);
        }
        self.entries.retain(|e| e.remaining_sec > 0.0);
    }

    pub fn active(&self) -> &[ToastEntry] {
        &self.entries
    }
}

/// Directional radial wheel menu (`0` = up, clockwise).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RadialWheel {
    pub slices: Vec<String>,
    pub center_xy: [f32; 2],
    pub open: bool,
    pub selected: Option<usize>,
}

impl RadialWheel {
    pub fn new(slices: Vec<&str>) -> Self {
        Self {
            slices: slices.into_iter().map(str::to_owned).collect(),
            center_xy: [0.0, 0.0],
            open: false,
            selected: None,
        }
    }

    pub fn open(&mut self, cx: f32, cy: f32) {
        self.center_xy = [cx, cy];
        self.open = true;
        self.selected = None;
    }

    pub fn update_pointer(&mut self, x: f32, y: f32) -> Option<usize> {
        if !self.open || self.slices.is_empty() {
            return None;
        }
        let dx = x - self.center_xy[0];
        let dy = y - self.center_xy[1];
        if dx * dx + dy * dy < 16.0 * 16.0 {
            self.selected = None;
            return None;
        }
        // Angle clockwise starting from straight up (0, -1).
        let ang = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
        let idx = ((ang / std::f32::consts::TAU) * (self.slices.len() as f32)) as usize;
        let sel = idx.min(self.slices.len() - 1);
        self.selected = Some(sel);
        Some(sel)
    }
}
