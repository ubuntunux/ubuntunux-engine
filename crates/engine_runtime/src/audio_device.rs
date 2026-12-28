//! Pure-Rust `cpal` audio output stream with lock-free SPSC command ring,
//! BGM crossfade, voice stealing, `SimEvent` router, and headless CI fallback (`Phase 9-B`).

use crate::audio::{
    AudioBus, AudioBusVolumes, DecodedAudioClip, MixTelemetry, SpatialAudioEngine3D,
};
use core_math::Vec3;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use crossbeam_channel::{Receiver, Sender, bounded};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Active audio backend selected at startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AudioBackendMode {
    CpalHardware,
    HeadlessNullSink,
}

/// Non-blocking audio command sent from simulation/runtime into the mixer ring.
#[derive(Clone, Debug)]
pub enum AudioCommand {
    PlayOneShot3D {
        clip_key: String,
        bus: AudioBus,
        position: Vec3,
        volume: f32,
        max_distance_m: f32,
    },
    CrossfadeBgm {
        clip_key: String,
        target_volume: f32,
        fade_sec: f32,
    },
    SetListener {
        pos: Vec3,
        forward: Vec3,
        right: Vec3,
    },
    SetBusVolumes(AudioBusVolumes),
    StopAll,
}

/// Diagnostic snapshot of the active audio output device & mixer counters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AudioDeviceStatus {
    pub backend_mode: AudioBackendMode,
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub max_voices: usize,
    pub active_voices: usize,
    pub voices_stolen: u64,
    pub total_frames_mixed: u64,
    pub bgm_fading: bool,
}

/// Equal-power crossfade state between looping BGM/ambient beds.
#[derive(Clone, Debug, Default)]
pub struct BgmCrossfadeController {
    current_id: Option<u64>,
    outgoing_id: Option<u64>,
    elapsed_sec: f32,
    duration_sec: f32,
    target_volume: f32,
    outgoing_volume: f32,
}

impl BgmCrossfadeController {
    pub fn start_crossfade(
        &mut self,
        engine: &mut SpatialAudioEngine3D,
        clip_key: String,
        target_volume: f32,
        fade_sec: f32,
    ) {
        if let Some(old_out) = self.outgoing_id.take() {
            engine.stop_instance(old_out);
        }
        self.outgoing_id = self.current_id.take();
        self.outgoing_volume = self.target_volume;
        let id = engine.spawn_3d(clip_key, AudioBus::Music, Vec3::zeros(), 0.0, 1000.0, true);
        self.current_id = Some(id);
        self.target_volume = target_volume.max(0.0);
        self.elapsed_sec = 0.0;
        self.duration_sec = fade_sec.max(0.0);
        if self.duration_sec <= 1e-4 {
            engine.set_instance_volume(id, self.target_volume);
            if let Some(old) = self.outgoing_id.take() {
                engine.stop_instance(old);
            }
        }
    }

    pub fn advance(&mut self, engine: &mut SpatialAudioEngine3D, dt_sec: f32) {
        if self.outgoing_id.is_none() && self.current_id.is_none() {
            return;
        }
        if self.duration_sec <= 1e-4 {
            return;
        }
        self.elapsed_sec += dt_sec.max(0.0);
        let t = (self.elapsed_sec / self.duration_sec).clamp(0.0, 1.0);
        let angle = t * std::f32::consts::FRAC_PI_2;
        if let Some(cur) = self.current_id {
            engine.set_instance_volume(cur, self.target_volume * angle.sin());
        }
        if let Some(out) = self.outgoing_id {
            engine.set_instance_volume(out, self.outgoing_volume * angle.cos());
        }
        if t >= 1.0
            && let Some(out) = self.outgoing_id.take()
        {
            engine.stop_instance(out);
            self.duration_sec = 0.0;
        }
    }

    pub fn reset(&mut self) {
        self.current_id = None;
        self.outgoing_id = None;
        self.elapsed_sec = 0.0;
        self.duration_sec = 0.0;
    }

    pub fn is_fading(&self) -> bool {
        self.outgoing_id.is_some()
    }
}

/// Shared audio mixer state fed by a bounded lock-free command ring.
pub struct AudioMixerState {
    pub engine: SpatialAudioEngine3D,
    rx: Receiver<AudioCommand>,
    pub sample_rate: u32,
    pub max_voices: usize,
    pub voices_stolen: u64,
    pub total_frames_mixed: u64,
    pub bgm: BgmCrossfadeController,
    pub last_telemetry: MixTelemetry,
}

impl AudioMixerState {
    fn new(
        rx: Receiver<AudioCommand>,
        clips: BTreeMap<String, DecodedAudioClip>,
        sample_rate: u32,
        max_voices: usize,
    ) -> Self {
        let mut engine = SpatialAudioEngine3D::new();
        for (k, v) in clips {
            engine.register_clip(k, v);
        }
        Self {
            engine,
            rx,
            sample_rate: sample_rate.max(8_000),
            max_voices: max_voices.max(1),
            voices_stolen: 0,
            total_frames_mixed: 0,
            bgm: BgmCrossfadeController::default(),
            last_telemetry: MixTelemetry {
                frames_mixed: 0,
                active_voices: 0,
                left_rms: 0.0,
                right_rms: 0.0,
                peak_dbfs: -120.0,
            },
        }
    }

    fn drain_commands(&mut self) {
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                AudioCommand::PlayOneShot3D {
                    clip_key,
                    bus,
                    position,
                    volume,
                    max_distance_m,
                } => {
                    if !self.engine.has_clip(&clip_key) {
                        continue;
                    }
                    while self.engine.active_voice_count() >= self.max_voices {
                        if self.engine.steal_quietest_one_shot() {
                            self.voices_stolen += 1;
                        } else {
                            break;
                        }
                    }
                    self.engine
                        .spawn_3d(clip_key, bus, position, volume, max_distance_m, false);
                }
                AudioCommand::CrossfadeBgm {
                    clip_key,
                    target_volume,
                    fade_sec,
                } => {
                    if self.engine.has_clip(&clip_key) {
                        self.bgm.start_crossfade(
                            &mut self.engine,
                            clip_key,
                            target_volume,
                            fade_sec,
                        );
                    }
                }
                AudioCommand::SetListener {
                    pos,
                    forward,
                    right,
                } => self.engine.update_listener(pos, forward, right),
                AudioCommand::SetBusVolumes(vols) => self.engine.volumes = vols,
                AudioCommand::StopAll => {
                    self.engine.stop_all();
                    self.bgm.reset();
                }
            }
        }
    }

    pub fn mix_stereo_block(&mut self, frames: usize) -> (Vec<[f32; 2]>, MixTelemetry) {
        self.drain_commands();
        let dt_sec = frames as f32 / self.sample_rate as f32;
        self.bgm.advance(&mut self.engine, dt_sec);
        let (buf, tel) = self.engine.mix_block_stereo(frames);
        self.total_frames_mixed += frames as u64;
        self.last_telemetry = tel;
        (buf, tel)
    }
}

/// Pure-Rust `cpal` output stream with automatic headless null-sink fallback.
pub struct CpalAudioOutput {
    tx: Sender<AudioCommand>,
    backend_mode: AudioBackendMode,
    device_name: String,
    sample_rate: u32,
    channels: u16,
    max_voices: usize,
    mixer: Arc<Mutex<AudioMixerState>>,
    #[allow(dead_code)]
    stream: Option<Stream>,
}

impl CpalAudioOutput {
    pub fn start(
        clips: BTreeMap<String, DecodedAudioClip>,
        max_voices: usize,
        prefer_headless: bool,
    ) -> Self {
        let (tx, rx) = bounded(256);
        let mut backend_mode = AudioBackendMode::HeadlessNullSink;
        let mut device_name = "headless_null_sink".to_owned();
        let mut sample_rate = 48_000_u32;
        let mut channels = 2_u16;
        let mut stream_opt: Option<Stream> = None;
        let mixer = Arc::new(Mutex::new(AudioMixerState::new(
            rx,
            clips,
            sample_rate,
            max_voices,
        )));

        if !prefer_headless
            && let Some(dev) = cpal::default_host().default_output_device()
            && let Ok(supported) = dev.default_output_config()
        {
            let fmt = supported.sample_format();
            let cfg: StreamConfig = supported.into();
            sample_rate = cfg.sample_rate.0;
            channels = cfg.channels;
            if let Ok(mut guard) = mixer.lock() {
                guard.sample_rate = sample_rate;
            }
            let dev_name = dev.name().unwrap_or_else(|_| "cpal_default".to_owned());
            let built = build_cpal_stream(&dev, &cfg, fmt, Arc::clone(&mixer));
            if let Ok(s) = built
                && s.play().is_ok()
            {
                backend_mode = AudioBackendMode::CpalHardware;
                device_name = dev_name;
                stream_opt = Some(s);
            }
        }

        Self {
            tx,
            backend_mode,
            device_name,
            sample_rate,
            channels,
            max_voices: max_voices.max(1),
            mixer,
            stream: stream_opt,
        }
    }

    pub fn send(&self, cmd: AudioCommand) -> bool {
        self.tx.try_send(cmd).is_ok()
    }

    /// Mixes a stereo block directly on the calling thread (for headless CI or deterministic checks).
    pub fn pump_headless_block(&self, frames: usize) -> MixTelemetry {
        match self.mixer.lock() {
            Ok(mut guard) => guard.mix_stereo_block(frames).1,
            Err(_) => MixTelemetry {
                frames_mixed: 0,
                active_voices: 0,
                left_rms: 0.0,
                right_rms: 0.0,
                peak_dbfs: -120.0,
            },
        }
    }

    pub fn status(&self) -> AudioDeviceStatus {
        let (active_voices, voices_stolen, total_frames_mixed, bgm_fading) = match self.mixer.lock()
        {
            Ok(g) => (
                g.engine.active_voice_count(),
                g.voices_stolen,
                g.total_frames_mixed,
                g.bgm.is_fading(),
            ),
            Err(_) => (0, 0, 0, false),
        };
        AudioDeviceStatus {
            backend_mode: self.backend_mode,
            device_name: self.device_name.clone(),
            sample_rate: self.sample_rate,
            channels: self.channels,
            max_voices: self.max_voices,
            active_voices,
            voices_stolen,
            total_frames_mixed,
            bgm_fading,
        }
    }
}

fn fill_interleaved<T>(
    out: &mut [T],
    channels: usize,
    mixer: &Arc<Mutex<AudioMixerState>>,
    convert: fn(f32) -> T,
) where
    T: Copy,
{
    let ch = channels.max(1);
    let frames = out.len() / ch;
    let mixed = match mixer.try_lock() {
        Ok(mut g) => Some(g.mix_stereo_block(frames).0),
        Err(_) => None,
    };
    for f in 0..frames {
        let [l, r] = mixed.as_ref().map_or([0.0, 0.0], |m| m[f]);
        let base = f * ch;
        if ch == 1 {
            out[base] = convert((l + r) * 0.5);
        } else {
            out[base] = convert(l);
            out[base + 1] = convert(r);
            for slot in out.iter_mut().take(base + ch).skip(base + 2) {
                *slot = convert(0.0);
            }
        }
    }
}

fn build_cpal_stream(
    dev: &cpal::Device,
    cfg: &StreamConfig,
    fmt: SampleFormat,
    mixer: Arc<Mutex<AudioMixerState>>,
) -> Result<Stream, cpal::BuildStreamError> {
    let ch = cfg.channels as usize;
    let err_fn = |_err| {};
    match fmt {
        SampleFormat::F32 => dev.build_output_stream(
            cfg,
            move |data: &mut [f32], _| fill_interleaved(data, ch, &mixer, |s| s),
            err_fn,
            None,
        ),
        SampleFormat::I16 => dev.build_output_stream(
            cfg,
            move |data: &mut [i16], _| {
                fill_interleaved(data, ch, &mixer, |s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => dev.build_output_stream(
            cfg,
            move |data: &mut [u16], _| {
                fill_interleaved(data, ch, &mixer, |s| {
                    ((s.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65535.0) as u16
                })
            },
            err_fn,
            None,
        ),
        _ => Err(cpal::BuildStreamError::StreamConfigNotSupported),
    }
}

/// Mapping from a gameplay/simulation event tag to a `.bank` audio clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AudioRouteEntry {
    pub clip_key: String,
    pub bus: AudioBus,
    pub volume: f32,
    pub max_distance_m: f32,
}

/// Simulation-emitted audio event carrying exact simulation tick for `ImpactSync` checks.
#[derive(Clone, Debug, PartialEq)]
pub struct SimAudioEvent {
    pub tick: u64,
    pub event_tag: String,
    pub position: Vec3,
}

/// Recorded audio transient timestamped with the simulation tick that dispatched it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AudioTransientRecord {
    pub tick: u64,
    pub event_tag: String,
    pub clip_key: String,
}

/// Routes `SimAudioEvent` messages into [`CpalAudioOutput`] while logging transient ticks.
#[derive(Clone, Debug, Default)]
pub struct SimAudioRouter {
    routes: BTreeMap<String, AudioRouteEntry>,
    pub transients: Vec<AudioTransientRecord>,
}

impl SimAudioRouter {
    pub fn bind(&mut self, event_tag: impl Into<String>, entry: AudioRouteEntry) {
        self.routes.insert(event_tag.into(), entry);
    }

    pub fn dispatch(&mut self, ev: &SimAudioEvent, out: &CpalAudioOutput) -> bool {
        let Some(entry) = self.routes.get(&ev.event_tag) else {
            return false;
        };
        let ok = out.send(AudioCommand::PlayOneShot3D {
            clip_key: entry.clip_key.clone(),
            bus: entry.bus,
            position: ev.position,
            volume: entry.volume,
            max_distance_m: entry.max_distance_m,
        });
        if ok {
            self.transients.push(AudioTransientRecord {
                tick: ev.tick,
                event_tag: ev.event_tag.clone(),
                clip_key: entry.clip_key.clone(),
            });
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_clip(frames: usize) -> DecodedAudioClip {
        DecodedAudioClip {
            sample_rate: 48_000,
            channels: 1,
            samples: (0..frames).map(|i| (i as f32 * 0.08).sin() * 0.6).collect(),
        }
    }

    #[test]
    fn voice_stealing_bgm_crossfade_and_router_work_headless() {
        let mut clips = BTreeMap::new();
        clips.insert("hit".to_owned(), test_clip(4096));
        clips.insert("bgm_a".to_owned(), test_clip(8192));
        clips.insert("bgm_b".to_owned(), test_clip(8192));
        let out = CpalAudioOutput::start(clips, 4, true);
        assert_eq!(
            out.status().backend_mode,
            AudioBackendMode::HeadlessNullSink
        );

        let mut router = SimAudioRouter::default();
        router.bind(
            "hammer_hit",
            AudioRouteEntry {
                clip_key: "hit".to_owned(),
                bus: AudioBus::Sfx,
                volume: 0.9,
                max_distance_m: 30.0,
            },
        );
        for i in 0..8 {
            assert!(router.dispatch(
                &SimAudioEvent {
                    tick: 10 + i,
                    event_tag: "hammer_hit".to_owned(),
                    position: Vec3::new(i as f32 * 2.0, 0.0, 0.0),
                },
                &out
            ));
        }
        let tel = out.pump_headless_block(256);
        assert!(tel.left_rms > 0.0 || tel.right_rms > 0.0);
        let st = out.status();
        assert!(st.voices_stolen >= 4, "expected >=4 stolen, got {st:?}");
        assert_eq!(router.transients.len(), 8);
        assert_eq!(router.transients[0].tick, 10);

        out.send(AudioCommand::CrossfadeBgm {
            clip_key: "bgm_a".to_owned(),
            target_volume: 0.5,
            fade_sec: 0.0,
        });
        out.send(AudioCommand::CrossfadeBgm {
            clip_key: "bgm_b".to_owned(),
            target_volume: 0.5,
            fade_sec: 0.02,
        });
        out.pump_headless_block(512);
        assert!(out.status().bgm_fading);
        out.pump_headless_block(1024);
        assert!(!out.status().bgm_fading);
    }
}
