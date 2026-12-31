//! Pure CPU `.matinst` parser supporting both `StoneAge` (`RustEngine3D`) and `blender_addon_v2`
//! material instance JSON schemas into 128-byte [`MaterialDataGpu`] + [`SurfaceArchetype`].
//!
//! Zero `unsafe`, zero direct `std::fs` calls.

use crate::rhi::RenderError;
use crate::rhi_vk::{
    MaterialDataGpu, SHADING_DEFAULT_LIT, SHADING_FOLIAGE, SHADING_STYLIZED_TOON,
    SHADING_SUBSURFACE_FACE, SHADING_UNLIT, SurfaceArchetype,
};
use serde_json::Value;

/// Parsed `.matinst` payload ready for multi-slot bindless registration.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedMaterialInstance {
    pub name: String,
    pub gpu: MaterialDataGpu,
    pub archetype: SurfaceArchetype,
    pub albedo_tex: Option<String>,
    pub normal_tex: Option<String>,
    pub orm_tex: Option<String>,
    pub emissive_tex: Option<String>,
    pub detail_tex: Option<String>,
}

fn find_param<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let params = root.get("material_parameters");
    for &k in keys {
        if let Some(p) = params.and_then(|m| m.get(k)) {
            return Some(p);
        }
        if let Some(v) = root.get(k) {
            return Some(v);
        }
    }
    None
}

fn read_str(root: &Value, keys: &[&str]) -> Option<String> {
    find_param(root, keys)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn read_f32(root: &Value, keys: &[&str], default: f32) -> f32 {
    find_param(root, keys)
        .and_then(|v| v.as_f64())
        .map(|f| f as f32)
        .unwrap_or(default)
}

fn read_vec4(root: &Value, keys: &[&str], default: [f32; 4]) -> [f32; 4] {
    let Some(arr) = find_param(root, keys).and_then(|v| v.as_array()) else {
        return default;
    };
    let mut out = default;
    for (i, slot) in out.iter_mut().enumerate() {
        if let Some(f) = arr.get(i).and_then(|v| v.as_f64()) {
            *slot = f as f32;
        }
    }
    out
}

fn read_vec3(root: &Value, keys: &[&str], default: [f32; 3]) -> [f32; 3] {
    let v = read_vec4(root, keys, [default[0], default[1], default[2], 1.0]);
    [v[0], v[1], v[2]]
}

fn infer_archetype_and_shading(root: &Value, name: &str) -> (SurfaceArchetype, f32) {
    let hint = read_str(
        root,
        &[
            "surface_archetype",
            "shadingModel",
            "shading_model",
            "shader",
        ],
    )
    .unwrap_or_default()
    .to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    let key = format!("{hint} {n}");

    if key.contains("water") || key.contains("ocean") {
        (SurfaceArchetype::WaterOcean, SHADING_DEFAULT_LIT)
    } else if key.contains("foliage") || key.contains("leaf") || key.contains("grass") {
        (SurfaceArchetype::FoliageWind, SHADING_FOLIAGE)
    } else if key.contains("face") || key.contains("skin") || key.contains("subsurface") {
        (SurfaceArchetype::CharacterFace, SHADING_SUBSURFACE_FACE)
    } else if key.contains("skinned") || key.contains("character") {
        (SurfaceArchetype::Skinned, SHADING_DEFAULT_LIT)
    } else if key.contains("landscape") || key.contains("terrain") || key.contains("cdlod") {
        (SurfaceArchetype::LandscapeCdlod, SHADING_DEFAULT_LIT)
    } else if key.contains("triplanar") || key.contains("cliff") {
        (SurfaceArchetype::Triplanar, SHADING_DEFAULT_LIT)
    } else if key.contains("toon") || key.contains("stylized") {
        (SurfaceArchetype::Standard, SHADING_STYLIZED_TOON)
    } else if key.contains("unlit") {
        (SurfaceArchetype::Standard, SHADING_UNLIT)
    } else {
        (SurfaceArchetype::Standard, SHADING_DEFAULT_LIT)
    }
}

/// Parses a `.matinst` JSON file from either StoneAge or `blender_addon_v2` conventions.
pub fn parse_matinst_json(raw: &[u8]) -> Result<ParsedMaterialInstance, RenderError> {
    let root: Value = serde_json::from_slice(raw).map_err(|e| RenderError::TextureDecode {
        path: "matinst".to_owned(),
        reason: e.to_string(),
    })?;
    let name = read_str(&root, &["material_name", "name"]).unwrap_or_else(|| "material".to_owned());
    let (archetype, shading_id) = infer_archetype_and_shading(&root, &name);

    let base_color = read_vec4(
        &root,
        &["base_color_factor", "colorBase", "baseColor"],
        [1.0, 1.0, 1.0, 1.0],
    );
    let emissive_rgb = read_vec3(
        &root,
        &["emissive_factor", "emissiveColor", "emissive"],
        [0.0, 0.0, 0.0],
    );
    let emissive_intensity = read_f32(&root, &["emissiveIntensity", "emissive_intensity"], 0.0);
    let roughness = read_f32(&root, &["roughness_factor", "roughness"], 0.55).clamp(0.04, 1.0);
    let metallic = read_f32(&root, &["metallic_factor", "metallic"], 0.05).clamp(0.0, 1.0);
    let alpha_cutoff = read_f32(&root, &["alphaCutoff", "alpha_cutoff"], 0.0);
    let ambient = read_f32(&root, &["ambientStrength", "ambient_strength"], 1.0);
    let wind_weight = read_f32(&root, &["windWeight", "wind_weight"], 0.0);
    let sss = read_f32(&root, &["subsurfaceStrength", "subsurface_strength"], 0.0);
    let detail_scale = read_f32(&root, &["detailScale", "detail_scale"], 1.0);
    let uv_scale = read_vec4(&root, &["uvScale", "uv_scale"], [1.0, 1.0, 0.0, 0.0]);

    let albedo_tex = read_str(
        &root,
        &["textureBase", "albedo_texture", "baseColorTexture"],
    );
    let normal_tex = read_str(&root, &["textureNormal", "normal_texture", "normalTexture"]);
    let orm_tex = read_str(
        &root,
        &["textureMaterial", "orm_texture", "metallicRoughnessTexture"],
    );
    let emissive_tex = read_str(
        &root,
        &["textureEmissive", "emissive_texture", "emissiveTexture"],
    );
    let detail_tex = read_str(&root, &["textureDetail", "detail_texture"]);

    let gpu = MaterialDataGpu {
        base_color_factor: base_color,
        emissive_factor_intensity: [
            emissive_rgb[0],
            emissive_rgb[1],
            emissive_rgb[2],
            emissive_intensity,
        ],
        pbr_shading: [roughness, metallic, ambient, shading_id],
        textures_0: [0, 1, 2, 0],
        textures_1: [0, 0, 0, 0],
        surface_params_0: [uv_scale[0], uv_scale[1], alpha_cutoff, wind_weight],
        surface_params_1: [sss, 0.0, detail_scale, 1.0],
        extra_params: [0.0; 4],
    };

    Ok(ParsedMaterialInstance {
        name,
        gpu,
        archetype,
        albedo_tex,
        normal_tex,
        orm_tex,
        emissive_tex,
        detail_tex,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stoneage_and_blender_addon_matinst_formats() {
        let stoneage = br#"{
            "material_name": "pine_foliage",
            "shader": "foliage",
            "material_parameters": {
                "textureBase": "textures/pine_albedo.dds",
                "textureNormal": "textures/pine_nrm.dds",
                "textureMaterial": "textures/pine_orm.dds",
                "colorBase": [0.42, 0.68, 0.34, 1.0],
                "roughness": 0.72,
                "metallic": 0.0,
                "alphaCutoff": 0.45,
                "windWeight": 0.85,
                "subsurfaceStrength": 0.6
            }
        }"#;
        let p = parse_matinst_json(stoneage).expect("parse stoneage matinst");
        assert_eq!(p.archetype, SurfaceArchetype::FoliageWind);
        assert_eq!(p.gpu.pbr_shading[3], SHADING_FOLIAGE);
        assert_eq!(p.albedo_tex.as_deref(), Some("textures/pine_albedo.dds"));
        assert_eq!(p.normal_tex.as_deref(), Some("textures/pine_nrm.dds"));
        assert_eq!(p.orm_tex.as_deref(), Some("textures/pine_orm.dds"));
        assert!((p.gpu.surface_params_0[2] - 0.45).abs() < 1e-5);
        assert!((p.gpu.surface_params_0[3] - 0.85).abs() < 1e-5);

        let blender = br#"{
            "name": "golden_hammer_head",
            "surface_archetype": "standard",
            "base_color_factor": [0.95, 0.78, 0.28, 1.0],
            "roughness_factor": 0.22,
            "metallic_factor": 0.96,
            "emissive_factor": [1.0, 0.8, 0.2],
            "emissive_intensity": 1.4,
            "albedo_texture": "textures/hammer_albedo.dds"
        }"#;
        let b = parse_matinst_json(blender).expect("parse blender matinst");
        assert_eq!(b.archetype, SurfaceArchetype::Standard);
        assert!((b.gpu.pbr_shading[1] - 0.96).abs() < 1e-5);
        assert!((b.gpu.emissive_factor_intensity[3] - 1.4).abs() < 1e-5);
        assert_eq!(b.albedo_tex.as_deref(), Some("textures/hammer_albedo.dds"));
    }
}
