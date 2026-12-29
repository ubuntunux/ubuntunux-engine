use crate::rhi::RenderError;
use core_math::{Vec3, look_at_lh, perspective_lh_reverse_z_vk};
use core_schema::{CameraState, RenderFramePacket, ScreenSpaceEntityBbox};
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder};
use nalgebra::{Matrix4, Vector4};

/// Computes camera-relative `(view, view_proj)` matrices using `f64` subtraction on CPU
/// before casting to `f32` (`ADR-008` Camera-Relative Rendering invariant).
pub fn compute_camera_relative_matrices(
    camera: &CameraState,
    aspect_override: Option<f32>,
) -> (Matrix4<f32>, Matrix4<f32>) {
    let rel_target = Vec3::new(
        (f64::from(camera.target.x) - f64::from(camera.position.x)) as f32,
        (f64::from(camera.target.y) - f64::from(camera.position.y)) as f32,
        (f64::from(camera.target.z) - f64::from(camera.position.z)) as f32,
    );
    let view = look_at_lh(&Vec3::zeros(), &rel_target, &camera.up);
    let aspect = aspect_override.unwrap_or(camera.aspect).max(0.01);
    let proj = perspective_lh_reverse_z_vk(aspect, camera.fov_deg, camera.near, camera.far);
    (view, proj * view)
}

/// Projects each `DrawItem::world_aabb` into 2D viewport pixel coordinates (`ADR-011`).
pub fn project_entity_bboxes(
    packet: &RenderFramePacket,
    width: u32,
    height: u32,
) -> Vec<ScreenSpaceEntityBbox> {
    let aspect = (width.max(1) as f32) / (height.max(1) as f32);
    let (_, view_proj) = compute_camera_relative_matrices(&packet.camera, Some(aspect));
    let cam = &packet.camera.position;
    let wf = width as f32;
    let hf = height as f32;

    let mut out = Vec::with_capacity(packet.opaque_draws.len() + packet.transparent_draws.len());
    for draw in packet
        .opaque_draws
        .iter()
        .chain(packet.transparent_draws.iter())
    {
        let mn = &draw.world_aabb.min;
        let mx = &draw.world_aabb.max;
        let corners = [
            [mn.x, mn.y, mn.z],
            [mx.x, mn.y, mn.z],
            [mn.x, mx.y, mn.z],
            [mx.x, mx.y, mn.z],
            [mn.x, mn.y, mx.z],
            [mx.x, mn.y, mx.z],
            [mn.x, mx.y, mx.z],
            [mx.x, mx.y, mx.z],
        ];

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        let mut any_in_front = false;

        for c in corners {
            let rel = Vector4::new(
                (f64::from(c[0]) - f64::from(cam.x)) as f32,
                (f64::from(c[1]) - f64::from(cam.y)) as f32,
                (f64::from(c[2]) - f64::from(cam.z)) as f32,
                1.0,
            );
            let clip = view_proj * rel;
            if clip.w <= 1e-4 {
                continue;
            }
            any_in_front = true;
            let ndc_x = clip.x / clip.w;
            let ndc_y = clip.y / clip.w;
            let ndc_z = clip.z / clip.w;
            let px = (ndc_x * 0.5 + 0.5) * wf;
            let py = (ndc_y * 0.5 + 0.5) * hf;
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_y = min_y.min(py);
            max_y = max_y.max(py);
            min_z = min_z.min(ndc_z);
            max_z = max_z.max(ndc_z);
        }

        if !any_in_front {
            out.push(ScreenSpaceEntityBbox {
                entity: draw.entity,
                mesh: draw.mesh,
                material: draw.material,
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
                min_depth: 0.0,
                max_depth: 0.0,
                visible: false,
            });
            continue;
        }

        let cx0 = min_x.clamp(0.0, wf);
        let cy0 = min_y.clamp(0.0, hf);
        let cx1 = max_x.clamp(0.0, wf);
        let cy1 = max_y.clamp(0.0, hf);
        let bw = (cx1 - cx0).max(0.0);
        let bh = (cy1 - cy0).max(0.0);
        let visible = bw > 0.0 && bh > 0.0 && max_z >= 0.0 && min_z <= 1.0;

        out.push(ScreenSpaceEntityBbox {
            entity: draw.entity,
            mesh: draw.mesh,
            material: draw.material,
            x: cx0,
            y: cy0,
            width: bw,
            height: bh,
            min_depth: min_z.clamp(0.0, 1.0),
            max_depth: max_z.clamp(0.0, 1.0),
            visible,
        });
    }
    out
}

/// Encodes tightly packed RGBA8 pixels into PNG bytes strictly in memory.
pub fn encode_rgba8_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, RenderError> {
    let expected = (width as usize) * (height as usize) * 4;
    if rgba.len() != expected {
        return Err(RenderError::PngEncode(format!(
            "buffer size {} does not match {width}x{height} RGBA8 ({expected})",
            rgba.len()
        )));
    }
    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(rgba, width, height, ColorType::Rgba8.into())
        .map_err(|err| RenderError::PngEncode(err.to_string()))?;
    Ok(out)
}

/// Decodes in-memory PNG bytes into tightly packed `(width, height, rgba8)`.
pub fn decode_rgba8_png(png_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), RenderError> {
    let img = image::load_from_memory_with_format(png_bytes, image::ImageFormat::Png)
        .map_err(|err| RenderError::PngEncode(err.to_string()))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok((w, h, img.into_raw()))
}
