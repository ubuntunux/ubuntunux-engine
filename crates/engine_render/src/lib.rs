//! Layer 2 Vulkan 1.3 renderer (`engine_render`).
//!
//! Only `src/rhi_vk/*.rs` may use `unsafe` for Ash Vulkan FFI. All asset decoders
//! consume [`core_schema::VirtualAssetIo`] with zero direct `std::fs` calls.

mod assets;
mod capture;
mod procedural;
mod rhi;
pub mod rhi_vk;

pub use assets::{load_dds_texture, load_gltf_static_mesh};
pub use capture::{compute_camera_relative_matrices, encode_rgba8_png, project_entity_bboxes};
pub use procedural::{
    build_procedural_box_mesh, build_procedural_checker_texture, build_procedural_cylinder_mesh,
    build_procedural_hammer_fighter_mesh, build_solid_rgba_texture,
};
pub use rhi::{
    CpuMeshData, CpuTextureData, MaterialParams, MipSlice, OffscreenFrameResult, RenderError,
    RendererConfig, ShaderBinaryPair, StaticVertex, TextureFormat, WindowFrameMetrics,
};
pub use rhi_vk::{VkRenderer, compute_timestamp_mask, timestamp_ticks_to_ms};

#[cfg(test)]
mod tests {
    use super::*;
    use core_ids::{AssetGuid, EntityId};
    use core_math::{Aabb, Transform, Vec3};
    use core_schema::{
        CameraState, DrawItem, EnvironmentFrameState, InMemoryAssetIo, RenderFramePacket,
    };
    use ddsfile::{AlphaMode, D3D10ResourceDimension, Dds, DxgiFormat, NewDxgiParams};

    fn assert_mesh_outward_cw_winding(mesh: &CpuMeshData) {
        for (ti, tri) in mesh.indices.chunks_exact(3).enumerate() {
            let v0 = mesh.vertices[tri[0] as usize];
            let v1 = mesh.vertices[tri[1] as usize];
            let v2 = mesh.vertices[tri[2] as usize];
            let p0 = Vec3::from(v0.position);
            let p1 = Vec3::from(v1.position);
            let p2 = Vec3::from(v2.position);
            let avg_n = Vec3::from(v0.normal) + Vec3::from(v1.normal) + Vec3::from(v2.normal);
            let cross = (p1 - p0).cross(&(p2 - p0));
            assert!(
                cross.dot(&avg_n) > 0.0,
                "{} triangle {ti} has inverted winding: cross={cross:?}, n={avg_n:?}",
                mesh.name
            );
        }
    }

    #[test]
    fn procedural_meshes_have_outward_clockwise_winding() {
        assert_mesh_outward_cw_winding(&build_procedural_box_mesh([0.5, 0.5, 0.5], 0.5));
        assert_mesh_outward_cw_winding(&build_procedural_cylinder_mesh(4.0, 0.2, 0.0, 16));
        assert_mesh_outward_cw_winding(&build_procedural_hammer_fighter_mesh([0.45, 0.95, 0.45]));
    }

    #[test]
    fn project_entity_bboxes_distinguishes_visible_and_behind_camera() {
        let cam = CameraState {
            position: Vec3::new(0.0, 2.0, -6.0),
            target: Vec3::new(0.0, 1.0, 0.0),
            up: Vec3::new(0.0, 1.0, 0.0),
            fov_deg: 60.0,
            near: 0.1,
            far: 200.0,
            aspect: 16.0 / 9.0,
        };
        let guid = AssetGuid::from_logical_path("meshes/box.gltf");
        let packet = RenderFramePacket {
            tick: 1,
            alpha: 1.0,
            camera: cam,
            environment: EnvironmentFrameState::default(),
            opaque_draws: vec![
                DrawItem {
                    entity: EntityId::new(0, 1),
                    mesh: guid,
                    material: guid,
                    world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    prev_world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    camera_relative_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    prev_camera_relative_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    world_aabb: Aabb::new(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0)),
                    skin_offset: None,
                    skin_count: 0,
                },
                DrawItem {
                    entity: EntityId::new(1, 1),
                    mesh: guid,
                    material: guid,
                    world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    prev_world_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    camera_relative_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    prev_camera_relative_matrix: Transform::IDENTITY.to_cols_array_2d(),
                    world_aabb: Aabb::new(Vec3::new(-1.0, 0.0, -20.0), Vec3::new(1.0, 2.0, -18.0)),
                    skin_offset: None,
                    skin_count: 0,
                },
            ],
            transparent_draws: Vec::new(),
            skin_matrices: Vec::new(),
            ui_primitives: Vec::new(),
            debug_primitives: Vec::new(),
        };

        let bboxes = project_entity_bboxes(&packet, 1280, 720);
        assert_eq!(bboxes.len(), 2);
        assert!(bboxes[0].visible);
        assert!(bboxes[0].width > 10.0 && bboxes[0].height > 10.0);
        assert!(!bboxes[1].visible);
    }

    #[test]
    fn load_dds_texture_decodes_synthetic_bc1_and_upgrades_srgb() {
        let mut dds = Dds::new_dxgi(NewDxgiParams {
            height: 4,
            width: 4,
            depth: None,
            format: DxgiFormat::BC1_UNorm,
            mipmap_levels: Some(1),
            array_layers: None,
            caps2: None,
            is_cubemap: false,
            resource_dimension: D3D10ResourceDimension::Texture2D,
            alpha_mode: AlphaMode::Unknown,
        })
        .unwrap();
        dds.data = vec![0u8; 8];
        let mut raw = Vec::new();
        dds.write(&mut raw).unwrap();

        let mut io = InMemoryAssetIo::new();
        io.insert("textures/test_bc1.dds", raw).unwrap();

        let tex = load_dds_texture(&io, "textures/test_bc1.dds", true).unwrap();
        assert_eq!(tex.format, TextureFormat::Bc1RgbaSrgb);
        assert_eq!(tex.width, 4);
        assert_eq!(tex.height, 4);
        assert_eq!(tex.mips.len(), 1);
    }
}
