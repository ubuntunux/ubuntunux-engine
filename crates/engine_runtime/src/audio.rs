//! Pure-Rust 3D spatial audio mixer & hybrid `.bank` VFS loader (`Phase 5`, `ADR-003`).
//!
//! Decodes cooked `.ogg` payloads via `vorbis_rs` (zero C `SDL2_mixer` DLLs),
//! applies bus routing, inverse-distance attenuation, and constant-power stereo panning.

use core_math::Vec3;
use core_schema::VirtualAssetIo;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Cursor;
use thiserror::Error;
use vorbis_rs::VorbisDecoder;

#[derive(Debug, Error)]
pub enum AudioRuntimeError {
    #[error("VFS error: {0}")]
    Vfs(#[from] core_schema::AssetIoError),
    #[error("bank JSON parse error: {0}")]
    BankJson(String),
    #[error("Ogg Vorbis decode error: {0}")]
    OggDecode(String),
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AudioBus {
    Master,
    Sfx,
    Music,
    Ui,
    Voice,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioBusVolumes {
    pub master: f32,
    pub sfx: f32,
    pub music: f32,
    pub ui: f32,
    pub voice: f32,
}

impl Default for AudioBusVolumes {
    fn default() -> Self {
        Self {
            master: 1.0,
            sfx: 0.9,
            music: 0.7,
            ui: 0.8,
            voice: 1.0,
        }
    }
}

impl AudioBusVolumes {
    pub fn gain_for(&self, bus: AudioBus) -> f32 {
        let b = match bus {
            AudioBus::Master => 1.0,
            AudioBus::Sfx => self.sfx,
            AudioBus::Music => self.music,
            AudioBus::Ui => self.ui,
            AudioBus::Voice => self.voice,
        };
        (self.master * b).clamp(0.0, 2.0)
    }
}

#[derive(Clone, Debug)]
pub struct DecodedAudioClip {
    pub sample_rate: u32,
    pub channels: usize,
    /// Interleaved `f32` samples (length = frames * channels).
    pub samples: Vec<f32>,
}

impl DecodedAudioClip {
    pub fn frame_count(&self) -> usize {
        self.samples.len() / self.channels.max(1)
    }

    pub fn sample_mono(&self, frame_idx: usize) -> f32 {
        let c = self.channels.max(1);
        let base = frame_idx * c;
        if base + c > self.samples.len() {
            return 0.0;
        }
        let sum: f32 = self.samples[base..base + c].iter().sum();
        sum / c as f32
    }
}

/// Decodes raw Ogg Vorbis bytes into an interleaved `f32` [`DecodedAudioClip`].
pub fn decode_ogg_bytes(ogg_bytes: &[u8]) -> Result<DecodedAudioClip, AudioRuntimeError> {
    let mut decoder = VorbisDecoder::new(Cursor::new(ogg_bytes))
        .map_err(|err| AudioRuntimeError::OggDecode(err.to_string()))?;
    let sample_rate = decoder.sampling_frequency().get();
    let channels = decoder.channels().get() as usize;
    let mut samples = Vec::new();
    while let Some(block) = decoder
        .decode_audio_block()
        .map_err(|err| AudioRuntimeError::OggDecode(err.to_string()))?
    {
        let ch_data = block.samples();
        let frames = ch_data.first().map(|c| c.len()).unwrap_or(0);
        for f in 0..frames {
            for ch in ch_data {
                samples.push(ch[f]);
            }
        }
    }
    Ok(DecodedAudioClip {
        sample_rate,
        channels: channels.max(1),
        samples,
    })
}

/// Loads a cooked hybrid `.bank` JSON descriptor and its referenced `.ogg` audio via `VirtualAssetIo`.
pub fn load_bank_from_vfs(
    io: &dyn VirtualAssetIo,
    bank_path: &str,
) -> Result<(String, DecodedAudioClip), AudioRuntimeError> {
    let raw = io.read_bytes(bank_path)?;
    let val: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|e| AudioRuntimeError::BankJson(e.to_string()))?;
    let bank_id = val
        .get("bank_id")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_owned();
    let ogg_field = val
        .get("cooked_ogg_path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AudioRuntimeError::BankJson("missing cooked_ogg_path".to_owned()))?;

    let ogg_bytes = io.read_bytes(ogg_field).or_else(|_| {
        let dir = bank_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let fname = ogg_field.rsplit('/').next().unwrap_or(ogg_field);
        let fallback = if dir.is_empty() {
            fname.to_owned()
        } else {
            format!("{dir}/{fname}")
        };
        io.read_bytes(&fallback)
    })?;
    Ok((bank_id, decode_ogg_bytes(&ogg_bytes)?))
}

#[derive(Clone, Debug)]
pub struct SpatialAudioInstance {
    pub id: u64,
    pub clip_key: String,
    pub bus: AudioBus,
    pub position: Vec3,
    pub volume: f32,
    pub max_distance_m: f32,
    pub cursor_frame: usize,
    pub looping: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MixTelemetry {
    pub frames_mixed: usize,
    pub active_voices: usize,
    pub left_rms: f32,
    pub right_rms: f32,
    pub peak_dbfs: f32,
}

/// Pure-Rust 3D spatial audio engine with listener-relative panning & distance attenuation.
pub struct SpatialAudioEngine3D {
    pub volumes: AudioBusVolumes,
    listener_pos: Vec3,
    listener_right: Vec3,
    clips: BTreeMap<String, DecodedAudioClip>,
    instances: Vec<SpatialAudioInstance>,
    next_id: u64,
}

impl Default for SpatialAudioEngine3D {
    fn default() -> Self {
        Self::new()
    }
}

impl SpatialAudioEngine3D {
    pub fn new() -> Self {
        Self {
            volumes: AudioBusVolumes::default(),
            listener_pos: Vec3::zeros(),
            listener_right: Vec3::x(),
            clips: BTreeMap::new(),
            instances: Vec::new(),
            next_id: 1,
        }
    }

    pub fn update_listener(&mut self, pos: Vec3, _forward: Vec3, right: Vec3) {
        self.listener_pos = pos;
        let len = right.magnitude();
        self.listener_right = if len > 1e-4 { right / len } else { Vec3::x() };
    }

    pub fn register_clip(&mut self, key: impl Into<String>, clip: DecodedAudioClip) {
        self.clips.insert(key.into(), clip);
    }

    pub fn spawn_3d(
        &mut self,
        clip_key: impl Into<String>,
        bus: AudioBus,
        position: Vec3,
        volume: f32,
        max_distance_m: f32,
        looping: bool,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.instances.push(SpatialAudioInstance {
            id,
            clip_key: clip_key.into(),
            bus,
            position,
            volume,
            max_distance_m: max_distance_m.max(0.5),
            cursor_frame: 0,
            looping,
        });
        id
    }

    pub fn update_instance_position(&mut self, id: u64, pos: Vec3) {
        if let Some(inst) = self.instances.iter_mut().find(|i| i.id == id) {
            inst.position = pos;
        }
    }

    pub fn set_instance_volume(&mut self, id: u64, volume: f32) {
        if let Some(inst) = self.instances.iter_mut().find(|i| i.id == id) {
            inst.volume = volume.max(0.0);
        }
    }

    pub fn stop_instance(&mut self, id: u64) -> bool {
        let before = self.instances.len();
        self.instances.retain(|i| i.id != id);
        self.instances.len() < before
    }

    pub fn stop_all(&mut self) {
        self.instances.clear();
    }

    pub fn has_clip(&self, key: &str) -> bool {
        self.clips.contains_key(key)
    }

    pub fn active_voice_count(&self) -> usize {
        self.instances.len()
    }

    pub fn active_one_shot_count(&self) -> usize {
        self.instances.iter().filter(|i| !i.looping).count()
    }

    /// Steals the lowest effective-gain non-looping voice to enforce voice budget caps.
    pub fn steal_quietest_one_shot(&mut self) -> bool {
        let mut worst: Option<(usize, f32)> = None;
        for (idx, inst) in self.instances.iter().enumerate() {
            if inst.looping {
                continue;
            }
            let dist = (inst.position - self.listener_pos).magnitude();
            let atten = (1.0 - dist / inst.max_distance_m).clamp(0.0, 1.0).powi(2);
            let gain = atten * inst.volume * self.volumes.gain_for(inst.bus);
            if worst.is_none_or(|(_, best_gain)| gain < best_gain) {
                worst = Some((idx, gain));
            }
        }
        if let Some((idx, _)) = worst {
            self.instances.swap_remove(idx);
            true
        } else {
            false
        }
    }

    /// Mixes `frames` stereo samples with constant-power panning and inverse-distance falloff.
    pub fn mix_block_stereo(&mut self, frames: usize) -> (Vec<[f32; 2]>, MixTelemetry) {
        let mut out = vec![[0.0_f32; 2]; frames];
        let active_voices = self.instances.len();
        for inst in &mut self.instances {
            let Some(clip) = self.clips.get(&inst.clip_key) else {
                continue;
            };
            let total_frames = clip.frame_count();
            if total_frames == 0 {
                continue;
            }
            let delta = inst.position - self.listener_pos;
            let dist = delta.magnitude();
            if dist >= inst.max_distance_m {
                if inst.looping {
                    inst.cursor_frame = (inst.cursor_frame + frames) % total_frames;
                } else {
                    inst.cursor_frame = (inst.cursor_frame + frames).min(total_frames);
                }
                continue;
            }
            let atten = ((1.0 - dist / inst.max_distance_m).clamp(0.0, 1.0)).powi(2);
            let pan = if dist > 1e-4 {
                (delta.dot(&self.listener_right) / dist).clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let angle = (pan * 0.5 + 0.5) * std::f32::consts::FRAC_PI_2;
            let gain_l = angle.cos() * atten * inst.volume * self.volumes.gain_for(inst.bus);
            let gain_r = angle.sin() * atten * inst.volume * self.volumes.gain_for(inst.bus);

            for dst in &mut out {
                if inst.cursor_frame >= total_frames {
                    if inst.looping {
                        inst.cursor_frame = 0;
                    } else {
                        break;
                    }
                }
                let s = clip.sample_mono(inst.cursor_frame);
                dst[0] = (dst[0] + s * gain_l).clamp(-1.0, 1.0);
                dst[1] = (dst[1] + s * gain_r).clamp(-1.0, 1.0);
                inst.cursor_frame += 1;
            }
        }
        self.instances.retain(|inst| {
            inst.looping
                || self
                    .clips
                    .get(&inst.clip_key)
                    .is_some_and(|c| inst.cursor_frame < c.frame_count())
        });

        let mut l_sq = 0.0_f32;
        let mut r_sq = 0.0_f32;
        let mut peak = 0.0_f32;
        for &[l, r] in &out {
            l_sq += l * l;
            r_sq += r * r;
            peak = peak.max(l.abs()).max(r.abs());
        }
        let n = frames.max(1) as f32;
        let peak_dbfs = if peak > 1e-6 {
            20.0 * peak.log10()
        } else {
            -120.0
        };
        (
            out,
            MixTelemetry {
                frames_mixed: frames,
                active_voices,
                left_rms: (l_sq / n).sqrt(),
                right_rms: (r_sq / n).sqrt(),
                peak_dbfs,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_audio_pans_left_right_and_attenuates_with_distance() {
        let sine: Vec<f32> = (0..1024).map(|i| (i as f32 * 0.1).sin() * 0.8).collect();
        let clip = DecodedAudioClip {
            sample_rate: 44100,
            channels: 1,
            samples: sine,
        };
        let mut eng = SpatialAudioEngine3D::new();
        eng.register_clip("hit", clip);
        eng.spawn_3d(
            "hit",
            AudioBus::Sfx,
            Vec3::new(-4.0, 0.0, 0.0),
            1.0,
            20.0,
            false,
        );
        let (_, left_tel) = eng.mix_block_stereo(512);
        assert!(left_tel.left_rms > left_tel.right_rms * 3.0);

        let mut eng_r = SpatialAudioEngine3D::new();
        eng_r.register_clip(
            "hit",
            DecodedAudioClip {
                sample_rate: 44100,
                channels: 1,
                samples: (0..1024).map(|i| (i as f32 * 0.1).sin() * 0.8).collect(),
            },
        );
        eng_r.spawn_3d(
            "hit",
            AudioBus::Sfx,
            Vec3::new(4.0, 0.0, 0.0),
            1.0,
            20.0,
            false,
        );
        let (_, right_tel) = eng_r.mix_block_stereo(512);
        assert!(right_tel.right_rms > right_tel.left_rms * 3.0);

        // Out-of-range one-shot voices must advance and expire instead of leaking forever.
        eng_r.spawn_3d(
            "hit",
            AudioBus::Sfx,
            Vec3::new(50.0, 0.0, 0.0),
            1.0,
            20.0,
            false,
        );
        let _ = eng_r.mix_block_stereo(2048);
        let (_, expired_tel) = eng_r.mix_block_stereo(64);
        assert_eq!(expired_tel.active_voices, 0);
    }
}
