//! Extended `VkRenderer` methods for StoneAge Ultra environment textures and multi-slot materials.

use crate::rhi::RenderError;
use crate::rhi_vk::{MaterialDataGpu, SurfaceArchetype, VkRenderer};
use core_ids::AssetGuid;
use core_schema::VirtualAssetIo;

impl VkRenderer {
    /// Registers a parsed `.matinst` with multi-slot bindless textures (`albedo/normal/orm/emissive`).
    pub fn register_material_instance(
        &mut self,
        guid: AssetGuid,
        gpu_mat: MaterialDataGpu,
        archetype: SurfaceArchetype,
        tex_slots_0: [Option<AssetGuid>; 4],
        tex_slots_1: [Option<AssetGuid>; 4],
    ) {
        if let Some(fg) = self.full_gfx.as_mut() {
            fg.register_material_instance(guid, gpu_mat, archetype, tex_slots_0, tex_slots_1);
        }
    }

    /// Loads StoneAge precomputed atmosphere & sky DDS files (`moon`, `milky_way`, `cloud_3d`,
    /// `noise_3d`, `transmittance`, `irradiance`, `scattering`) if present in `vfs`.
    pub fn load_stoneage_environment_textures(
        &mut self,
        vfs: &dyn VirtualAssetIo,
    ) -> Result<usize, RenderError> {
        let Some(fg) = self.full_gfx.as_mut() else {
            return Ok(0);
        };
        fg.load_stoneage_environment_textures(&self.ctx, vfs)
    }
}
