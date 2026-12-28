//! Native `1.0x` 3D `DebugWire` (Lines / AABBs / Spheres / Selection Outline) builder (`Phase 7-F`).

use crate::render_graph::{PassBuilder, RenderFeature, RenderGraph, RgResourceKind, RgUsage};
use core_math::{Aabb, Vec3};
use core_schema::DebugPrimitive;

/// GPU vertex matching `debug_wire.slang` (`28B`, `LINE_LIST`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct DebugWireVertex {
    pub position: [f32; 3],
    pub color_rgba: [f32; 4],
}
const _: () = assert!(std::mem::size_of::<DebugWireVertex>() == 28);

fn push_line(out: &mut Vec<DebugWireVertex>, a: [f32; 3], b: [f32; 3], color: [f32; 4]) {
    out.push(DebugWireVertex {
        position: a,
        color_rgba: color,
    });
    out.push(DebugWireVertex {
        position: b,
        color_rgba: color,
    });
}

fn push_aabb_edges(out: &mut Vec<DebugWireVertex>, aabb: &Aabb, cam_pos: Vec3, color: [f32; 4]) {
    let min = aabb.min - cam_pos;
    let max = aabb.max - cam_pos;
    let c = [
        [min.x, min.y, min.z],
        [max.x, min.y, min.z],
        [max.x, max.y, min.z],
        [min.x, max.y, min.z],
        [min.x, min.y, max.z],
        [max.x, min.y, max.z],
        [max.x, max.y, max.z],
        [min.x, max.y, max.z],
    ];
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (i, j) in EDGES {
        push_line(out, c[i], c[j], color);
    }
}

fn push_circle_axes(
    out: &mut Vec<DebugWireVertex>,
    center_cr: [f32; 3],
    radius: f32,
    color: [f32; 4],
) {
    const SEGS: usize = 16;
    for i in 0..SEGS {
        let a0 = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / SEGS as f32) * std::f32::consts::TAU;
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let [cx, cy, cz] = center_cr;
        // XY, XZ, YZ rings
        push_line(
            out,
            [cx + c0 * radius, cy + s0 * radius, cz],
            [cx + c1 * radius, cy + s1 * radius, cz],
            color,
        );
        push_line(
            out,
            [cx + c0 * radius, cy, cz + s0 * radius],
            [cx + c1 * radius, cy, cz + s1 * radius],
            color,
        );
        push_line(
            out,
            [cx, cy + c0 * radius, cz + s0 * radius],
            [cx, cy + c1 * radius, cz + s1 * radius],
            color,
        );
    }
}

/// Converts `DebugPrimitive` entries + optional selected AABB into camera-relative `LINE_LIST` vertices.
pub fn build_debug_wire_vertices(
    primitives: &[DebugPrimitive],
    camera_world_pos: Vec3,
    selected_aabb: Option<Aabb>,
) -> Vec<DebugWireVertex> {
    let mut out = Vec::with_capacity(primitives.len() * 24 + 24);
    for prim in primitives {
        match prim {
            DebugPrimitive::Line {
                start,
                end,
                color_rgba,
            } => {
                push_line(
                    &mut out,
                    [
                        start[0] - camera_world_pos.x,
                        start[1] - camera_world_pos.y,
                        start[2] - camera_world_pos.z,
                    ],
                    [
                        end[0] - camera_world_pos.x,
                        end[1] - camera_world_pos.y,
                        end[2] - camera_world_pos.z,
                    ],
                    *color_rgba,
                );
            }
            DebugPrimitive::Aabb { aabb, color_rgba } => {
                push_aabb_edges(&mut out, aabb, camera_world_pos, *color_rgba);
            }
            DebugPrimitive::Sphere {
                center,
                radius,
                color_rgba,
            } => {
                push_circle_axes(
                    &mut out,
                    [
                        center[0] - camera_world_pos.x,
                        center[1] - camera_world_pos.y,
                        center[2] - camera_world_pos.z,
                    ],
                    *radius,
                    *color_rgba,
                );
            }
        }
    }
    if let Some(sel) = selected_aabb {
        let pad = Vec3::new(0.08, 0.08, 0.08);
        let expanded = Aabb::new(sel.min - pad, sel.max + pad);
        push_aabb_edges(
            &mut out,
            &expanded,
            camera_world_pos,
            [1.0, 0.85, 0.15, 1.0],
        );
    }
    out
}

#[derive(Clone, Debug)]
pub struct DebugWireFeature {
    pub enabled: bool,
    pub display_width: u32,
    pub display_height: u32,
}

impl Default for DebugWireFeature {
    fn default() -> Self {
        Self {
            enabled: true,
            display_width: 640,
            display_height: 360,
        }
    }
}

impl RenderFeature for DebugWireFeature {
    fn id(&self) -> &'static str {
        "debug_wire_overlay_1x"
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn declare_resources(&self, graph: &mut RenderGraph, builder: &mut PassBuilder) {
        let disp = graph.get_or_create_resource(
            "display_output_1x",
            RgResourceKind::ColorAttachment,
            self.display_width,
            self.display_height,
            false,
        );
        builder.write(disp, RgUsage::WriteColor);
    }
}
