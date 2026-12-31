//! Container UI components: `ScrollView`/`Scrollbar`, `TabBar`/`TabContainer`,
//! `PopupModal`, and `ConfirmDialog`.

use crate::ui_widgets::{UiStyledQuad, UiWidgetTheme, point_in_rect};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScrollbarDrag {
    pub dragging: bool,
    pub grab_offset_y: f32,
}

/// Vertical scrollable container with wheel + thumb drag and rounded clip mask.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScrollView {
    pub id: String,
    pub rect_xywh: [f32; 4],
    pub content_height: f32,
    offset_y: f32,
    pub scrollbar_width_px: f32,
    pub drag: ScrollbarDrag,
}

impl ScrollView {
    pub fn new(id: impl Into<String>, rect_xywh: [f32; 4], content_height: f32) -> Self {
        Self {
            id: id.into(),
            rect_xywh,
            content_height: content_height.max(0.0),
            offset_y: 0.0,
            scrollbar_width_px: 10.0,
            drag: ScrollbarDrag::default(),
        }
    }

    pub fn offset_y(&self) -> f32 {
        self.offset_y
    }

    pub fn max_scroll(&self) -> f32 {
        (self.content_height - self.rect_xywh[3]).max(0.0)
    }

    pub fn set_offset(&mut self, y: f32) {
        self.offset_y = y.clamp(0.0, self.max_scroll());
    }

    pub fn on_wheel(&mut self, delta_y: f32) {
        self.set_offset(self.offset_y - delta_y * 0.4);
    }

    pub fn clip_rect_xyxy(&self) -> [f32; 4] {
        [
            self.rect_xywh[0],
            self.rect_xywh[1],
            self.rect_xywh[0] + self.rect_xywh[2],
            self.rect_xywh[1] + self.rect_xywh[3],
        ]
    }

    pub fn thumb_rect(&self) -> [f32; 4] {
        let [rx, ry, rw, rh] = self.rect_xywh;
        let max_s = self.max_scroll();
        let ratio = if self.content_height > 1.0 {
            (rh / self.content_height).clamp(0.12, 1.0)
        } else {
            1.0
        };
        let th = rh * ratio;
        let ty = if max_s > 0.0 {
            ry + (self.offset_y / max_s) * (rh - th)
        } else {
            ry
        };
        [
            rx + rw - self.scrollbar_width_px - 2.0,
            ty,
            self.scrollbar_width_px,
            th,
        ]
    }

    pub fn on_pointer_down(&mut self, x: f32, y: f32) -> bool {
        let thumb = self.thumb_rect();
        if point_in_rect(x, y, thumb) {
            self.drag.dragging = true;
            self.drag.grab_offset_y = y - thumb[1];
            true
        } else {
            false
        }
    }

    pub fn on_pointer_move(&mut self, y: f32) {
        if !self.drag.dragging {
            return;
        }
        let rh = self.rect_xywh[3];
        let th = self.thumb_rect()[3];
        let avail = (rh - th).max(1.0);
        let t = ((y - self.drag.grab_offset_y - self.rect_xywh[1]) / avail).clamp(0.0, 1.0);
        self.set_offset(t * self.max_scroll());
    }

    pub fn on_pointer_up(&mut self) {
        self.drag.dragging = false;
    }

    pub fn emit_quads(&self, theme: &UiWidgetTheme, base_layer: i32) -> Vec<UiStyledQuad> {
        let [rx, ry, rw, rh] = self.rect_xywh;
        let track = [
            rx + rw - self.scrollbar_width_px - 2.0,
            ry,
            self.scrollbar_width_px,
            rh,
        ];
        vec![
            UiStyledQuad::bordered(
                self.rect_xywh,
                [0.0; 4],
                theme.bg_panel,
                theme.corner_radius_px,
                theme.border_width_px,
                base_layer,
            ),
            UiStyledQuad::solid(track, theme.bg_header, 4.0, base_layer + 1),
            UiStyledQuad::solid(self.thumb_rect(), theme.accent, 4.0, base_layer + 2),
        ]
    }
}

/// Horizontal tab bar selector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TabBar {
    pub id: String,
    pub labels: Vec<String>,
    pub active_index: usize,
}

impl TabBar {
    pub fn new(id: impl Into<String>, labels: Vec<&str>) -> Self {
        Self {
            id: id.into(),
            labels: labels.into_iter().map(str::to_owned).collect(),
            active_index: 0,
        }
    }

    pub fn select(&mut self, index: usize) {
        if index < self.labels.len() {
            self.active_index = index;
        }
    }

    pub fn emit_quads(
        &self,
        rect_xywh: [f32; 4],
        theme: &UiWidgetTheme,
        base_layer: i32,
    ) -> Vec<UiStyledQuad> {
        if self.labels.is_empty() {
            return Vec::new();
        }
        let w = rect_xywh[2] / (self.labels.len() as f32);
        self.labels
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let col = if i == self.active_index {
                    theme.accent
                } else {
                    theme.bg_control
                };
                UiStyledQuad::bordered(
                    [
                        rect_xywh[0] + w * (i as f32) + 2.0,
                        rect_xywh[1],
                        w - 4.0,
                        rect_xywh[3],
                    ],
                    [0.0; 4],
                    col,
                    6.0,
                    1.0,
                    base_layer,
                )
            })
            .collect()
    }
}

/// Tab bar paired with active panel index management.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TabContainer {
    pub bar: TabBar,
}

impl TabContainer {
    pub fn new(id: impl Into<String>, labels: Vec<&str>) -> Self {
        Self {
            bar: TabBar::new(id, labels),
        }
    }

    pub fn active_index(&self) -> usize {
        self.bar.active_index
    }

    pub fn select(&mut self, index: usize) {
        self.bar.select(index);
    }

    pub fn hit_test_tab(&mut self, bar_rect: [f32; 4], x: f32, y: f32) -> Option<usize> {
        if !point_in_rect(x, y, bar_rect) || self.bar.labels.is_empty() {
            return None;
        }
        let rel_x = (x - bar_rect[0]).max(0.0);
        let idx = ((rel_x / bar_rect[2].max(1.0)) * (self.bar.labels.len() as f32)) as usize;
        let clamped = idx.min(self.bar.labels.len() - 1);
        self.bar.active_index = clamped;
        Some(clamped)
    }
}

/// Modal popup window with dimmed backdrop, input capture, and Escape dismiss.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PopupModal {
    pub id: String,
    pub title: String,
    pub rect_xywh: [f32; 4],
    open: bool,
}

impl PopupModal {
    pub fn new(id: impl Into<String>, title: impl Into<String>, rect_xywh: [f32; 4]) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            rect_xywh,
            open: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn toggle(&mut self) -> bool {
        self.open = !self.open;
        self.open
    }

    /// Modal blocks pointer input everywhere on screen while open.
    pub fn captures_input(&self, _x: f32, _y: f32) -> bool {
        self.open
    }

    pub fn on_escape(&mut self) -> bool {
        if self.open {
            self.open = false;
            true
        } else {
            false
        }
    }

    pub fn emit_quads(
        &self,
        viewport_wh: [f32; 2],
        theme: &UiWidgetTheme,
        base_layer: i32,
    ) -> Vec<UiStyledQuad> {
        if !self.open {
            return Vec::new();
        }
        let header = [
            self.rect_xywh[0],
            self.rect_xywh[1],
            self.rect_xywh[2],
            38.0,
        ];
        vec![
            UiStyledQuad::solid(
                [0.0, 0.0, viewport_wh[0], viewport_wh[1]],
                theme.backdrop_dim,
                0.0,
                base_layer,
            ),
            UiStyledQuad::bordered(
                self.rect_xywh,
                [0.0; 4],
                theme.bg_panel,
                theme.corner_radius_px,
                theme.border_width_px,
                base_layer + 1,
            ),
            UiStyledQuad::solid(
                header,
                theme.bg_header,
                theme.corner_radius_px,
                base_layer + 2,
            ),
        ]
    }
}

/// Modal confirmation dialog (`OK` / `Cancel`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConfirmDialog {
    pub modal: PopupModal,
    pub message: String,
    pub confirm_label: String,
    pub cancel_label: String,
}

impl ConfirmDialog {
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        message: impl Into<String>,
        rect_xywh: [f32; 4],
    ) -> Self {
        Self {
            modal: PopupModal::new(id, title, rect_xywh),
            message: message.into(),
            confirm_label: "Confirm".to_owned(),
            cancel_label: "Cancel".to_owned(),
        }
    }
}
