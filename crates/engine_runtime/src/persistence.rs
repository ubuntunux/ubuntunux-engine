//! Version-tolerant atomic JSON persistence for generic saves & user options (`Phase 9-C`).
//! Tolerates missing fields (`#[serde(default)]`), unknown enum variants (`#[serde(other)]`),
//! and preserves unrecognized future fields (`#[serde(flatten)]`) across roundtrips.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PersistenceError {
    #[error("persistence IO error at '{path}': {detail}")]
    Io { path: String, detail: String },
    #[error("persistence JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("save checksum mismatch: expected {expected}, actual {actual}")]
    ChecksumMismatch { expected: String, actual: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OptionsUpscalerMode {
    Native,
    #[default]
    TaauRcas,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SaveDifficulty {
    Story,
    #[default]
    Standard,
    Hard,
    #[serde(other)]
    Unknown,
}

fn default_locale() -> String {
    "ko".to_owned()
}
fn default_volume() -> f32 {
    0.8
}
fn default_mouse_sens() -> f32 {
    0.0025
}
fn default_render_scale() -> f32 {
    1.0
}
fn default_width() -> u32 {
    1920
}
fn default_height() -> u32 {
    1080
}

/// Additive-only graphics preset & post-fx options stored in `options.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct GraphicsOptionsConfig {
    pub quality_preset: String,
    pub enable_pcss: bool,
    pub enable_dpsm: bool,
    pub enable_ocean: bool,
    pub enable_clouds: bool,
    pub enable_volumetric_fog: bool,
    pub enable_gtao: bool,
    pub enable_ssr: bool,
    pub enable_ssgi: bool,
    pub enable_bloom: bool,
    pub enable_dof: bool,
    pub enable_motion_blur: bool,
    pub enable_outline: bool,
    pub enable_retro_16bit: bool,
    pub tonemap: String,
    pub lut_preset: String,
}

impl Default for GraphicsOptionsConfig {
    fn default() -> Self {
        Self {
            quality_preset: "ultra".to_owned(),
            enable_pcss: true,
            enable_dpsm: true,
            enable_ocean: true,
            enable_clouds: true,
            enable_volumetric_fog: true,
            enable_gtao: true,
            enable_ssr: true,
            enable_ssgi: true,
            enable_bloom: true,
            enable_dof: true,
            enable_motion_blur: true,
            enable_outline: false,
            enable_retro_16bit: false,
            tonemap: "agx_punchy".to_owned(),
            lut_preset: "none".to_owned(),
        }
    }
}

/// Forward/backward-compatible user options DTO.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct UserOptionsConfig {
    pub locale: String,
    pub master_volume: f32,
    pub sfx_volume: f32,
    pub music_volume: f32,
    pub ui_volume: f32,
    pub mouse_sensitivity: f32,
    pub render_scale: f32,
    pub upscaler_mode: OptionsUpscalerMode,
    pub vsync: bool,
    pub window_width: u32,
    pub window_height: u32,
    pub window_mode: crate::display::WindowMode,
    pub monitor_index: Option<usize>,
    pub graphics: GraphicsOptionsConfig,
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, serde_json::Value>,
}

impl Default for UserOptionsConfig {
    fn default() -> Self {
        Self {
            locale: default_locale(),
            master_volume: default_volume(),
            sfx_volume: default_volume(),
            music_volume: 0.65,
            ui_volume: default_volume(),
            mouse_sensitivity: default_mouse_sens(),
            render_scale: default_render_scale(),
            upscaler_mode: OptionsUpscalerMode::TaauRcas,
            vsync: false,
            window_width: default_width(),
            window_height: default_height(),
            window_mode: crate::display::WindowMode::FullScreenBorderless,
            monitor_index: None,
            graphics: GraphicsOptionsConfig::default(),
            unknown_fields: BTreeMap::new(),
        }
    }
}

/// Forward/backward-compatible generic game save payload.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct GenericSaveState {
    pub slot_name: String,
    pub scene_path: String,
    pub player_position: [f32; 3],
    pub player_yaw_rad: f32,
    pub flags: BTreeMap<String, bool>,
    pub counters: BTreeMap<String, i64>,
    pub difficulty: SaveDifficulty,
    pub inventory_tags: Vec<String>,
    #[serde(flatten)]
    pub unknown_fields: BTreeMap<String, serde_json::Value>,
}

/// Versioned envelope wrapping any serializable save/options payload with BLAKE3 integrity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaveEnvelope<T> {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub saved_tick: u64,
    #[serde(default)]
    pub checksum_blake3: String,
    #[serde(default)]
    pub payload: T,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveWriteReport {
    pub path: String,
    pub bytes_written: usize,
    pub checksum_blake3: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SaveLoadResult<T> {
    pub envelope: SaveEnvelope<T>,
    pub checksum_valid: bool,
}

pub fn compute_payload_blake3<T: Serialize>(payload: &T) -> Result<String, PersistenceError> {
    let bytes = serde_json::to_vec(payload)?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

pub fn parse_save_tolerant(
    bytes: &[u8],
) -> Result<SaveEnvelope<GenericSaveState>, PersistenceError> {
    Ok(serde_json::from_slice(bytes)?)
}

pub fn parse_options_tolerant(bytes: &[u8]) -> Result<UserOptionsConfig, PersistenceError> {
    Ok(serde_json::from_slice(bytes)?)
}

/// Atomic temp-file-then-rename save/options store rooted in a caller-owned directory.
#[derive(Clone, Debug)]
pub struct PersistenceStore {
    root_dir: PathBuf,
}

impl PersistenceStore {
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        Self {
            root_dir: root_dir.as_ref().to_path_buf(),
        }
    }

    pub fn save_atomic<T: Serialize>(
        &self,
        rel_name: &str,
        schema_version: u32,
        game_id: &str,
        saved_tick: u64,
        payload: &T,
    ) -> Result<SaveWriteReport, PersistenceError> {
        let checksum_blake3 = compute_payload_blake3(payload)?;
        let env = SaveEnvelope {
            schema_version,
            game_id: game_id.to_owned(),
            saved_tick,
            checksum_blake3: checksum_blake3.clone(),
            payload,
        };
        let bytes = serde_json::to_vec_pretty(&env)?;
        let target = self.root_dir.join(rel_name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| PersistenceError::Io {
                path: parent.display().to_string(),
                detail: e.to_string(),
            })?;
        }
        let tmp = target.with_extension("tmp");
        fs::write(&tmp, &bytes).map_err(|e| PersistenceError::Io {
            path: tmp.display().to_string(),
            detail: e.to_string(),
        })?;
        fs::rename(&tmp, &target).map_err(|e| PersistenceError::Io {
            path: target.display().to_string(),
            detail: e.to_string(),
        })?;
        Ok(SaveWriteReport {
            path: target.display().to_string(),
            bytes_written: bytes.len(),
            checksum_blake3,
        })
    }

    pub fn load_tolerant<T: DeserializeOwned + Serialize + Default>(
        &self,
        rel_name: &str,
        require_valid_checksum: bool,
    ) -> Result<SaveLoadResult<T>, PersistenceError> {
        let target = self.root_dir.join(rel_name);
        let bytes = fs::read(&target).map_err(|e| PersistenceError::Io {
            path: target.display().to_string(),
            detail: e.to_string(),
        })?;
        let envelope: SaveEnvelope<T> = serde_json::from_slice(&bytes)?;
        let actual = compute_payload_blake3(&envelope.payload)?;
        let checksum_valid =
            !envelope.checksum_blake3.is_empty() && envelope.checksum_blake3 == actual;
        if require_valid_checksum && !checksum_valid {
            return Err(PersistenceError::ChecksumMismatch {
                expected: envelope.checksum_blake3,
                actual,
            });
        }
        Ok(SaveLoadResult {
            envelope,
            checksum_valid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerant_old_and_future_schemas_atomic_save_and_tamper_check() {
        // Old v1 partial save with unknown enum variant.
        let v1 = br#"{
            "schema_version": 1,
            "payload": {
                "slot_name": "slot1",
                "difficulty": "nightmare_dlc"
            }
        }"#;
        let parsed = parse_save_tolerant(v1).unwrap();
        assert_eq!(parsed.payload.slot_name, "slot1");
        assert_eq!(parsed.payload.difficulty, SaveDifficulty::Unknown);
        assert_eq!(parsed.payload.scene_path, "");

        // Future v3 save with extra unrecognized fields preserved across roundtrip.
        let v3 = br#"{
            "schema_version": 3,
            "payload": {
                "slot_name": "future",
                "difficulty": "hard",
                "new_v3_perk_tree": { "ember": 4 }
            }
        }"#;
        let p3 = parse_save_tolerant(v3).unwrap();
        assert!(p3.payload.unknown_fields.contains_key("new_v3_perk_tree"));
        let re_encoded = serde_json::to_vec(&p3).unwrap();
        assert!(String::from_utf8_lossy(&re_encoded).contains("new_v3_perk_tree"));

        let dir = std::env::temp_dir().join(format!("ubuntunux_p9c_save_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = PersistenceStore::new(&dir);
        store
            .save_atomic("slot1.save.json", 2, "golden_hammer", 120, &p3.payload)
            .unwrap();
        let ok = store
            .load_tolerant::<GenericSaveState>("slot1.save.json", true)
            .unwrap();
        assert!(ok.checksum_valid);
        assert!(
            ok.envelope
                .payload
                .unknown_fields
                .contains_key("new_v3_perk_tree")
        );

        // Tamper payload byte and verify checksum rejection.
        let p = dir.join("slot1.save.json");
        let tampered = fs::read_to_string(&p)
            .unwrap()
            .replace("\"future\"", "\"hacked\"");
        fs::write(&p, tampered).unwrap();
        assert!(
            store
                .load_tolerant::<GenericSaveState>("slot1.save.json", true)
                .is_err()
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
