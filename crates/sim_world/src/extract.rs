use crate::components::{PrevTransform, RenderMeshBinding};
use crate::world::SimWorld;
use core_math::{Transform, Vec3};
use core_schema::{DrawItem, RenderFramePacket};

/// Computes a column-major 4x4 transform matrix relative to `camera_pos`.
///
/// Subtraction is performed in `f64` FIRST on CPU before casting the resulting offset
/// to `f32` (`ADR-008` Camera-Relative Rendering invariant).
pub fn camera_relative_transform_matrix(entity_tf: &Transform, camera_pos: &Vec3) -> [[f32; 4]; 4] {
    let rel_x = (f64::from(entity_tf.position.x) - f64::from(camera_pos.x)) as f32;
    let rel_y = (f64::from(entity_tf.position.y) - f64::from(camera_pos.y)) as f32;
    let rel_z = (f64::from(entity_tf.position.z) - f64::from(camera_pos.z)) as f32;

    let mut rel_tf = *entity_tf;
    rel_tf.position = Vec3::new(rel_x, rel_y, rel_z);
    rel_tf.to_cols_array_2d()
}

/// Extracts an immutable [`RenderFramePacket`] in canonical entity order.
pub fn extract_render_packet(world: &SimWorld, alpha: f32) -> RenderFramePacket {
    let a = alpha.clamp(0.0, 1.0);
    let camera = world.camera().clone();
    let mut opaque_draws = Vec::new();
    let mut transparent_draws = Vec::new();

    for (id, ecs_entity) in world.entities_table().iter_canonical() {
        let Ok(binding) = world.ecs_world().get::<&RenderMeshBinding>(ecs_entity) else {
            continue;
        };
        let Ok(curr) = world.ecs_world().get::<&Transform>(ecs_entity) else {
            continue;
        };
        let prev = world
            .ecs_world()
            .get::<&PrevTransform>(ecs_entity)
            .map(|p| p.0)
            .unwrap_or(*curr);

        let interpolated = prev.lerp(&curr, a);
        let world_mat = interpolated.to_matrix();
        let draw = DrawItem {
            entity: id,
            mesh: binding.mesh,
            material: binding.material,
            world_matrix: interpolated.to_cols_array_2d(),
            prev_world_matrix: prev.to_cols_array_2d(),
            camera_relative_matrix: camera_relative_transform_matrix(
                &interpolated,
                &camera.position,
            ),
            prev_camera_relative_matrix: camera_relative_transform_matrix(&prev, &camera.position),
            world_aabb: binding.local_aabb.transform_by_matrix(&world_mat),
            skin_offset: None,
            skin_count: 0,
        };

        if binding.transparent {
            transparent_draws.push(draw);
        } else {
            opaque_draws.push(draw);
        }
    }

    RenderFramePacket {
        tick: world.tick(),
        alpha: a,
        camera,
        environment: world.environment().clone(),
        opaque_draws,
        transparent_draws,
        skin_matrices: Vec::new(),
        ui_primitives: Vec::new(),
        debug_primitives: Vec::new(),
        sprites_2d: Vec::new(),
        tile_chunks_2d: Vec::new(),
        lookdev: core_schema::LookDevPostFxSettings::default(),
        halton_jitter_px: core_math::halton_2_3(world.tick() as u32),
    }
}
