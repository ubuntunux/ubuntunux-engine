//! Camera presets and Time-of-Day sun arc for the Way-A `UltraShowcaseScene`.

use core_math::{Vec3, safe_normalize};
use core_schema::CameraState;
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UltraShowcaseCameraPreset {
    PanoramaCove = 1,
    SkinnedAndFace = 2,
    PbrAndGiAlcove = 3,
    TorchlitColonnade = 4,
    FoliageAndCaustics = 5,
    HiZOcclusionWall = 6,
}

impl UltraShowcaseCameraPreset {
    pub const ALL: [Self; 6] = [
        Self::PanoramaCove,
        Self::SkinnedAndFace,
        Self::PbrAndGiAlcove,
        Self::TorchlitColonnade,
        Self::FoliageAndCaustics,
        Self::HiZOcclusionWall,
    ];

    pub fn from_index(n: u32) -> Self {
        match n {
            2 => Self::SkinnedAndFace,
            3 => Self::PbrAndGiAlcove,
            4 => Self::TorchlitColonnade,
            5 => Self::FoliageAndCaustics,
            6 => Self::HiZOcclusionWall,
            _ => Self::PanoramaCove,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::PanoramaCove => "1. Panorama Cove",
            Self::SkinnedAndFace => "2. Skinned Sentinel & Face SSS",
            Self::PbrAndGiAlcove => "3. PBR & GI Alcove",
            Self::TorchlitColonnade => "4. Torchlit Colonnade",
            Self::FoliageAndCaustics => "5. Foliage & Caustics",
            Self::HiZOcclusionWall => "6. Hi-Z Occlusion Wall",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::PanoramaCove => "preset_1_panorama",
            Self::SkinnedAndFace => "preset_2_sentinel_face",
            Self::PbrAndGiAlcove => "preset_3_pbr_gi_alcove",
            Self::TorchlitColonnade => "preset_4_colonnade",
            Self::FoliageAndCaustics => "preset_5_foliage_caustics",
            Self::HiZOcclusionWall => "preset_6_hiz_wall",
        }
    }

    pub fn camera(self, aspect: f32) -> CameraState {
        let (pos, target, fov_deg) = match self {
            Self::PanoramaCove => (
                Vec3::new(22.0, 12.5, 29.0),
                Vec3::new(-2.0, 2.8, -4.0),
                56.0,
            ),
            Self::SkinnedAndFace => (Vec3::new(2.2, 3.6, 3.4), Vec3::new(0.2, 3.1, -2.2), 45.0),
            Self::PbrAndGiAlcove => (
                Vec3::new(-12.5, 4.2, 6.2),
                Vec3::new(-12.5, 3.6, -4.8),
                52.0,
            ),
            Self::TorchlitColonnade => {
                (Vec3::new(0.0, 4.0, 12.5), Vec3::new(0.0, 3.2, -10.5), 55.0)
            }
            Self::FoliageAndCaustics => {
                (Vec3::new(15.5, 6.2, 8.5), Vec3::new(20.0, 0.0, 24.0), 54.0)
            }
            Self::HiZOcclusionWall => (
                Vec3::new(11.0, 4.6, -12.0),
                Vec3::new(11.0, 4.5, -24.0),
                52.0,
            ),
        };
        CameraState {
            position: pos,
            target,
            up: Vec3::y(),
            fov_deg,
            near: 0.15,
            far: 420.0,
            aspect,
        }
    }
}

/// Smooth 0..24h Time-of-Day sun arc (6h dawn, 10.5h golden morning, 13h noon, 17.6h sunset).
pub fn sun_for_time_of_day(tod_hours: f32) -> (Vec3, f32) {
    let h = tod_hours.rem_euclid(24.0);
    let phase = ((h - 6.0) / 12.0) * PI;
    let elev = phase.sin();
    let az = (h - 6.0) / 24.0 * 2.0 * PI;
    let dir = safe_normalize(&Vec3::new(
        az.cos() * 0.85,
        elev.max(-0.45),
        az.sin() * 0.55 + 0.25,
    ));
    let intensity = (elev.clamp(0.0, 1.0) * 1.9 + 0.22).clamp(0.22, 2.2);
    (dir, intensity)
}
