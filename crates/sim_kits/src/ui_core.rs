//! Declarative `SlotMap` 2-Pass UI core (`Phase 5`, `ADR-006`).
//!
//! Pure CPU / zero GPU / zero IO:
//! - 2-pass layout (intrinsic bottom-up measurement + top-down placement)
//! - Rounded parent clip-mask preservation (`ClipMask::intersect`)
//! - 3/9-slice quad emission (`NineSliceSpec`)
//! - Directional gamepad/keyboard focus navigation + mouse hit-testing
//! - `query.ui_tree` JSON DTO (`schemars::JsonSchema`)

use core_ids::AssetGuid;
use core_schema::UiDrawCmd;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slotmap::{SlotMap, new_key_type};

new_key_type! {
    pub struct UiWidgetKey;
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiLayoutMode {
    Fixed,
    FlexRow { gap_px: f32 },
    FlexColumn { gap_px: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NineSliceSpec {
    /// `[left, right, top, bottom]` border pixel thicknesses.
    pub border_lrtb_px: [f32; 4],
    /// `[u0, v0, du, dv]` normalized texture atlas rect.
    pub uv_rect: [f32; 4],
    pub texture: AssetGuid,
}

/// Preserves rounded parent clip boundaries across nested scroll/panel widgets.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ClipMask {
    pub rect_xywh: [f32; 4],
    pub corner_radius_px: f32,
}

impl ClipMask {
    pub fn full_viewport(width: f32, height: f32) -> Self {
        Self {
            rect_xywh: [0.0, 0.0, width.max(0.0), height.max(0.0)],
            corner_radius_px: 0.0,
        }
    }

    /// Intersects parent clip rect with child bounds while preserving parent corner radius.
    pub fn intersect(self, child_rect: [f32; 4], child_radius: f32) -> Self {
        let ax0 = self.rect_xywh[0];
        let ay0 = self.rect_xywh[1];
        let ax1 = ax0 + self.rect_xywh[2];
        let ay1 = ay0 + self.rect_xywh[3];

        let bx0 = child_rect[0];
        let by0 = child_rect[1];
        let bx1 = bx0 + child_rect[2];
        let by1 = by0 + child_rect[3];

        let x0 = ax0.max(bx0);
        let y0 = ay0.max(by0);
        let x1 = ax1.min(bx1).max(x0);
        let y1 = ay1.min(by1).max(y0);
        let radius = self.corner_radius_px.max(child_radius);
        Self {
            rect_xywh: [x0, y0, x1 - x0, y1 - y0],
            corner_radius_px: radius,
        }
    }

    pub fn contains_point(self, x: f32, y: f32) -> bool {
        let [rx, ry, rw, rh] = self.rect_xywh;
        x >= rx && x <= rx + rw && y >= ry && y <= ry + rh
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiWidgetNode {
    pub id_tag: String,
    pub parent: Option<UiWidgetKey>,
    pub children: Vec<UiWidgetKey>,
    pub layout: UiLayoutMode,
    pub preferred_size: [f32; 2],
    /// `[left, right, top, bottom]` padding in pixels.
    pub padding: [f32; 4],
    pub corner_radius_px: f32,
    pub clip_children: bool,
    pub focusable: bool,
    pub label_l10n_key: Option<String>,
    pub text: String,
    pub color_rgba: [f32; 4],
    pub nine_slice: Option<NineSliceSpec>,
    pub z_layer: i32,
}

impl Default for UiWidgetNode {
    fn default() -> Self {
        Self {
            id_tag: String::new(),
            parent: None,
            children: Vec::new(),
            layout: UiLayoutMode::FlexColumn { gap_px: 4.0 },
            preferred_size: [0.0, 0.0],
            padding: [0.0; 4],
            corner_radius_px: 0.0,
            clip_children: false,
            focusable: false,
            label_l10n_key: None,
            text: String::new(),
            color_rgba: [1.0, 1.0, 1.0, 1.0],
            nine_slice: None,
            z_layer: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiPointerAction {
    None,
    Hovered(UiWidgetKey),
    Pressed(UiWidgetKey),
    Clicked(UiWidgetKey),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedWidgetRect {
    pub id_tag: String,
    pub rect_xywh: [f32; 4],
    pub clip_mask: ClipMask,
    pub focused: bool,
    #[serde(default)]
    pub hovered: bool,
    pub focusable: bool,
    pub label_l10n_key: Option<String>,
    pub text: String,
    pub z_layer: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiTreeDumpDto {
    pub viewport_xy: [f32; 2],
    pub widget_count: usize,
    pub focused_id_tag: Option<String>,
    pub widgets: Vec<ResolvedWidgetRect>,
}

/// Generational `SlotMap`-backed 2-pass declarative UI tree.
#[derive(Clone, Debug, Default)]
pub struct UiTree {
    nodes: SlotMap<UiWidgetKey, UiWidgetNode>,
    roots: Vec<UiWidgetKey>,
    focused: Option<UiWidgetKey>,
    hovered: Option<UiWidgetKey>,
    pressed: Option<UiWidgetKey>,
    last_viewport: [f32; 2],
    resolved_keys: Vec<UiWidgetKey>,
    resolved_rects: Vec<ResolvedWidgetRect>,
    measured_sizes: std::collections::BTreeMap<UiWidgetKey, [f32; 2]>,
}

impl UiTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_root(&mut self, mut node: UiWidgetNode) -> UiWidgetKey {
        node.parent = None;
        let key = self.nodes.insert(node);
        self.roots.push(key);
        key
    }

    pub fn add_child(
        &mut self,
        parent: UiWidgetKey,
        mut node: UiWidgetNode,
    ) -> Option<UiWidgetKey> {
        if !self.nodes.contains_key(parent) {
            return None;
        }
        node.parent = Some(parent);
        let key = self.nodes.insert(node);
        if let Some(p) = self.nodes.get_mut(parent) {
            p.children.push(key);
        }
        Some(key)
    }

    pub fn node_mut(&mut self, key: UiWidgetKey) -> Option<&mut UiWidgetNode> {
        self.nodes.get_mut(key)
    }

    pub fn node(&self, key: UiWidgetKey) -> Option<&UiWidgetNode> {
        self.nodes.get(key)
    }

    pub fn focused(&self) -> Option<UiWidgetKey> {
        self.focused
    }
    pub fn hovered(&self) -> Option<UiWidgetKey> {
        self.hovered
    }
    pub fn all_node_keys(&self) -> Vec<UiWidgetKey> {
        self.nodes.keys().collect()
    }

    pub fn set_focus(&mut self, key: Option<UiWidgetKey>) {
        self.focused = key.filter(|k| self.nodes.get(*k).is_some_and(|n| n.focusable));
        for (rk, rv) in self.resolved_keys.iter().zip(&mut self.resolved_rects) {
            rv.focused = Some(*rk) == self.focused;
        }
    }

    /// Removes a widget and all descendants cleanly.
    pub fn remove_subtree(&mut self, key: UiWidgetKey) {
        if let Some(parent) = self.nodes.get(key).and_then(|n| n.parent)
            && let Some(p) = self.nodes.get_mut(parent)
        {
            p.children.retain(|&c| c != key);
        }
        self.roots.retain(|&r| r != key);
        let mut stack = vec![key];
        while let Some(k) = stack.pop() {
            if let Some(node) = self.nodes.remove(k) {
                if self.focused == Some(k) {
                    self.focused = None;
                }
                stack.extend(node.children);
            }
        }
    }

    /// Pass 1 (bottom-up intrinsic sizing) + Pass 2 (top-down placement & rounded clip propagation).
    pub fn compute_layout(&mut self, viewport_w: f32, viewport_h: f32) -> &[ResolvedWidgetRect] {
        self.last_viewport = [viewport_w, viewport_h];
        self.measured_sizes.clear();
        self.resolved_keys.clear();
        self.resolved_rects.clear();

        let roots = self.roots.clone();
        for &r in &roots {
            self.measure_node(r);
        }
        let vp_clip = ClipMask::full_viewport(viewport_w, viewport_h);
        for &r in &roots {
            let size = self
                .measured_sizes
                .get(&r)
                .copied()
                .unwrap_or([viewport_w, viewport_h]);
            self.place_node(
                r,
                [0.0, 0.0, size[0].min(viewport_w), size[1].min(viewport_h)],
                vp_clip,
            );
        }
        &self.resolved_rects
    }

    pub fn resolved_widgets(&self) -> Vec<ResolvedWidgetRect> {
        self.resolved_rects.clone()
    }

    fn measure_node(&mut self, key: UiWidgetKey) -> [f32; 2] {
        let Some(node) = self.nodes.get(key).cloned() else {
            return [0.0, 0.0];
        };
        let mut content_w = 0.0_f32;
        let mut content_h = 0.0_f32;
        for (idx, &child) in node.children.iter().enumerate() {
            let cs = self.measure_node(child);
            match node.layout {
                UiLayoutMode::Fixed => {
                    content_w = content_w.max(cs[0]);
                    content_h = content_h.max(cs[1]);
                }
                UiLayoutMode::FlexRow { gap_px } => {
                    content_w += cs[0] + if idx > 0 { gap_px } else { 0.0 };
                    content_h = content_h.max(cs[1]);
                }
                UiLayoutMode::FlexColumn { gap_px } => {
                    content_w = content_w.max(cs[0]);
                    content_h += cs[1] + if idx > 0 { gap_px } else { 0.0 };
                }
            }
        }
        let pad_w = node.padding[0] + node.padding[1];
        let pad_h = node.padding[2] + node.padding[3];
        let size = [
            node.preferred_size[0].max(content_w + pad_w),
            node.preferred_size[1].max(content_h + pad_h),
        ];
        self.measured_sizes.insert(key, size);
        size
    }

    fn place_node(&mut self, key: UiWidgetKey, rect: [f32; 4], parent_clip: ClipMask) {
        let Some(node) = self.nodes.get(key).cloned() else {
            return;
        };
        let own_clip = parent_clip.intersect(rect, node.corner_radius_px);
        let child_clip = if node.clip_children {
            own_clip
        } else {
            parent_clip
        };
        self.resolved_keys.push(key);
        self.resolved_rects.push(ResolvedWidgetRect {
            id_tag: node.id_tag.clone(),
            rect_xywh: rect,
            clip_mask: own_clip,
            focused: self.focused == Some(key),
            hovered: self.hovered == Some(key),
            focusable: node.focusable,
            label_l10n_key: node.label_l10n_key.clone(),
            text: node.text.clone(),
            z_layer: node.z_layer,
        });

        let mut cursor_x = rect[0] + node.padding[0];
        let mut cursor_y = rect[1] + node.padding[2];
        for &child in &node.children {
            let cs = self
                .measured_sizes
                .get(&child)
                .copied()
                .unwrap_or([0.0, 0.0]);
            let child_rect = [cursor_x, cursor_y, cs[0], cs[1]];
            self.place_node(child, child_rect, child_clip);
            match node.layout {
                UiLayoutMode::Fixed => {}
                UiLayoutMode::FlexRow { gap_px } => cursor_x += cs[0] + gap_px,
                UiLayoutMode::FlexColumn { gap_px } => cursor_y += cs[1] + gap_px,
            }
        }
    }

    /// Directional gamepad/keyboard focus navigation across resolved focusable widgets.
    pub fn move_focus(&mut self, dx: f32, dy: f32) -> Option<UiWidgetKey> {
        let focusables: Vec<(UiWidgetKey, [f32; 2])> = self
            .resolved_keys
            .iter()
            .zip(&self.resolved_rects)
            .filter(|(_, r)| r.focusable)
            .map(|(k, r)| {
                (
                    *k,
                    [
                        r.rect_xywh[0] + r.rect_xywh[2] * 0.5,
                        r.rect_xywh[1] + r.rect_xywh[3] * 0.5,
                    ],
                )
            })
            .collect();
        if focusables.is_empty() {
            return None;
        }
        let Some(cur_key) = self.focused else {
            let first = focusables[0].0;
            self.set_focus(Some(first));
            return Some(first);
        };
        let Some(&(_, cur_pos)) = focusables.iter().find(|(k, _)| *k == cur_key) else {
            let first = focusables[0].0;
            self.set_focus(Some(first));
            return Some(first);
        };
        let mut best: Option<(UiWidgetKey, f32)> = None;
        for &(cand_key, pos) in &focusables {
            if cand_key == cur_key {
                continue;
            }
            let vx = pos[0] - cur_pos[0];
            let vy = pos[1] - cur_pos[1];
            let proj = vx * dx + vy * dy;
            if proj <= 1.0 {
                continue;
            }
            let dist_sq = vx * vx + vy * vy;
            let score = dist_sq / proj;
            if best.is_none_or(|(_, bs)| score < bs) {
                best = Some((cand_key, score));
            }
        }
        if let Some((next, _)) = best {
            self.set_focus(Some(next));
            Some(next)
        } else {
            Some(cur_key)
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<UiWidgetKey> {
        self.resolved_keys
            .iter()
            .zip(&self.resolved_rects)
            .rev()
            .find(|(_, r)| r.focusable && r.clip_mask.contains_point(x, y))
            .map(|(k, _)| *k)
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> Option<UiWidgetKey> {
        self.hovered = self.hit_test(x, y);
        for (rk, rv) in self.resolved_keys.iter().zip(&mut self.resolved_rects) {
            rv.hovered = Some(*rk) == self.hovered;
        }
        self.hovered
    }

    pub fn pointer_down(&mut self, x: f32, y: f32) -> Option<UiWidgetKey> {
        let hit = self.pointer_move(x, y);
        self.pressed = hit;
        hit
    }

    pub fn pointer_up(&mut self, x: f32, y: f32) -> UiPointerAction {
        let hit = self.pointer_move(x, y);
        let was_pressed = self.pressed.take();
        match (was_pressed, hit) {
            (Some(p), Some(h)) if p == h => {
                self.set_focus(Some(h));
                UiPointerAction::Clicked(h)
            }
            (_, Some(h)) => UiPointerAction::Hovered(h),
            _ => UiPointerAction::None,
        }
    }

    /// Emits renderer-agnostic draw commands (`9` quads for `NineSliceSpec`, `1` otherwise).
    pub fn emit_draw_commands(&self) -> Vec<UiDrawCmd> {
        let mut out = Vec::new();
        for (key, r) in self.resolved_keys.iter().zip(&self.resolved_rects) {
            let Some(node) = self.nodes.get(*key) else {
                continue;
            };
            let mut color = node.color_rgba;
            if r.focused || r.hovered {
                let boost = if r.focused { 0.18 } else { 0.10 };
                color = [
                    (color[0] + boost).min(1.0),
                    (color[1] + boost).min(1.0),
                    (color[2] + boost * 0.5).min(1.0),
                    color[3],
                ];
            }
            if let Some(ns) = node.nine_slice {
                let [x, y, w, h] = r.rect_xywh;
                let [bl, br, bt, bb] = ns.border_lrtb_px;
                let [u0, v0, du, dv] = ns.uv_rect;
                let sx = if bl + br > w && (bl + br) > 0.0 {
                    w / (bl + br)
                } else {
                    1.0
                };
                let sy = if bt + bb > h && (bt + bb) > 0.0 {
                    h / (bt + bb)
                } else {
                    1.0
                };
                let (bl, br, bt, bb) = (bl * sx, br * sx, bt * sy, bb * sy);
                let xs = [x, x + bl, (x + w - br).max(x + bl), x + w];
                let ys = [y, y + bt, (y + h - bb).max(y + bt), y + h];
                let us = [u0, u0 + du * 0.25, u0 + du * 0.75, u0 + du];
                let vs = [v0, v0 + dv * 0.25, v0 + dv * 0.75, v0 + dv];
                for gy in 0..3 {
                    for gx in 0..3 {
                        out.push(UiDrawCmd {
                            rect_xywh: [xs[gx], ys[gy], xs[gx + 1] - xs[gx], ys[gy + 1] - ys[gy]],
                            uv_rect: [us[gx], vs[gy], us[gx + 1] - us[gx], vs[gy + 1] - vs[gy]],
                            color_rgba: color,
                            texture: Some(ns.texture),
                            layer: node.z_layer,
                        });
                    }
                }
            } else {
                out.push(UiDrawCmd {
                    rect_xywh: r.rect_xywh,
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    color_rgba: color,
                    texture: None,
                    layer: node.z_layer,
                });
            }
        }
        out
    }

    pub fn query_ui_tree(&self) -> UiTreeDumpDto {
        UiTreeDumpDto {
            viewport_xy: self.last_viewport,
            widget_count: self.resolved_rects.len(),
            focused_id_tag: self
                .focused
                .and_then(|k| self.nodes.get(k))
                .map(|n| n.id_tag.clone()),
            widgets: self.resolved_widgets(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_core_2pass_layout_rounded_clip_9slice_and_gamepad_focus() {
        let mut tree = UiTree::new();
        let panel = tree.add_root(UiWidgetNode {
            id_tag: "campaign_panel".to_owned(),
            layout: UiLayoutMode::FlexRow { gap_px: 8.0 },
            padding: [12.0, 12.0, 10.0, 10.0],
            corner_radius_px: 14.0,
            clip_children: true,
            nine_slice: Some(NineSliceSpec {
                border_lrtb_px: [8.0, 8.0, 8.0, 8.0],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                texture: AssetGuid::from_logical_path("sprites/ui_panel.png"),
            }),
            ..UiWidgetNode::default()
        });
        let b1 = tree
            .add_child(
                panel,
                UiWidgetNode {
                    id_tag: "region_scorched".to_owned(),
                    preferred_size: [140.0, 48.0],
                    focusable: true,
                    label_l10n_key: Some("region.scorched_village".to_owned()),
                    text: "초토화된 마을".to_owned(),
                    ..UiWidgetNode::default()
                },
            )
            .unwrap();
        let b2 = tree
            .add_child(
                panel,
                UiWidgetNode {
                    id_tag: "region_chokepoint".to_owned(),
                    preferred_size: [140.0, 48.0],
                    focusable: true,
                    label_l10n_key: Some("region.iron_chokepoint".to_owned()),
                    text: "철벽 길목 요새".to_owned(),
                    ..UiWidgetNode::default()
                },
            )
            .unwrap();

        let layout_slice = tree.compute_layout(1280.0, 720.0);
        assert_eq!(layout_slice.len(), 3);
        let dump = tree.query_ui_tree();
        assert_eq!(dump.widget_count, 3);
        assert_eq!(dump.widgets[1].clip_mask.corner_radius_px, 14.0);
        assert_eq!(dump.widgets[2].rect_xywh[0], 12.0 + 140.0 + 8.0);

        // 9-slice panel + 2 button quads = 11 commands
        assert_eq!(tree.emit_draw_commands().len(), 11);

        // Gamepad directional focus right -> moves from b1 to b2
        tree.set_focus(Some(b1));
        assert_eq!(tree.move_focus(1.0, 0.0), Some(b2));
        assert_eq!(tree.hit_test(20.0, 20.0), Some(b1));

        // Verify tiny 9-slice borders scale proportionally with non-negative quads.
        let mut tiny = UiTree::new();
        tiny.add_root(UiWidgetNode {
            id_tag: "tiny_9slice".to_owned(),
            preferred_size: [10.0, 10.0],
            nine_slice: Some(NineSliceSpec {
                border_lrtb_px: [8.0, 8.0, 8.0, 8.0],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                texture: AssetGuid::from_logical_path("sprites/tiny.png"),
            }),
            ..UiWidgetNode::default()
        });
        tiny.compute_layout(100.0, 100.0);
        let quads = tiny.emit_draw_commands();
        assert_eq!(quads.len(), 9);
        assert!(
            quads
                .iter()
                .all(|q| q.rect_xywh[2] >= 0.0 && q.rect_xywh[3] >= 0.0)
        );
        let total_w: f32 = quads[..3].iter().map(|q| q.rect_xywh[2]).sum();
        assert!(
            (total_w - 10.0).abs() < 1e-4,
            "expected span 10.0, got {total_w}"
        );
    }
}
