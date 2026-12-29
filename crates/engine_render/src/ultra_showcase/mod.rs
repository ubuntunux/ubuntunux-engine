//! Self-contained, game-logic-free Way-A procedural showcase for `StoneAge Ultra` parity.

mod materials;
mod meshes;
mod presets;
mod scene;
mod textures;

pub use meshes::{
    build_box_cw, build_cliff_outcrop, build_coastal_terrain, build_crystal_obelisk,
    build_foliage_cluster, build_ocean_grid, build_skinned_sentinel, build_uv_sphere_cw,
    build_waterfall_sheet, evaluate_sentinel_bones, showcase_terrain_height,
};
pub use presets::{UltraShowcaseCameraPreset, sun_for_time_of_day};
pub use scene::UltraShowcaseScene;
pub use textures::ShowcaseTextureSet;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rhi::CpuMeshData;
    use core_math::Vec3;

    fn assert_cw(mesh: &CpuMeshData) {
        for (ti, tri) in mesh.indices.chunks_exact(3).enumerate() {
            let v0 = mesh.vertices[tri[0] as usize];
            let v1 = mesh.vertices[tri[1] as usize];
            let v2 = mesh.vertices[tri[2] as usize];
            let avg_n = Vec3::from(v0.normal) + Vec3::from(v1.normal) + Vec3::from(v2.normal);
            let cross = (Vec3::from(v1.position) - Vec3::from(v0.position))
                .cross(&(Vec3::from(v2.position) - Vec3::from(v0.position)));
            assert!(
                cross.dot(&avg_n) > 0.0,
                "{} tri {ti} inverted winding: cross={cross:?} n={avg_n:?}",
                mesh.name
            );
        }
    }

    #[test]
    fn showcase_solid_meshes_have_outward_cw_winding_and_bone_palette() {
        assert_cw(&build_box_cw("box", [1.0, 2.0, 3.0], 1.0));
        assert_cw(&build_uv_sphere_cw("sphere", 0.5, 16, 12));
        assert_cw(&build_cliff_outcrop(2.0, 1.0));
        let crystal = build_crystal_obelisk(0.6, 3.0);
        assert_cw(&crystal);
        for v in &crystal.vertices {
            let nxz = v.normal[0] * v.normal[0] + v.normal[2] * v.normal[2];
            if nxz > 0.25 && v.position[1] > 0.1 && v.position[1] < 2.1 {
                let radial = v.position[0] * v.normal[0] + v.position[2] * v.normal[2];
                assert!(radial > 0.0, "crystal side normal points inward: {v:?}");
            }
        }
        assert_cw(&build_ocean_grid());
        assert_cw(&build_coastal_terrain());
        assert_eq!(evaluate_sentinel_bones(1.25).len(), 12);
        let s = UltraShowcaseScene::generate();
        assert!(s.placements_len() >= 140);
    }
}
