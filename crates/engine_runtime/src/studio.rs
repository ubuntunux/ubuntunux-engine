//! HTTP + RFC 6455 WebSocket bidirectional live tuning server (`Phase 6`, `studio_web`).
//!
//! Strictly `unsafe_code = "forbid"`. Serves `studio_web/index.html`, `/api/state`,
//! and `/ws`, routing slider/curve/preset mutations through [`HotReloadBridge`].

use crate::bridge::HotReloadBridge;
use crate::studio_ws::{read_ws_frame, websocket_accept_key, write_ws_frame};
use core_schema::{TuningParamDescriptor, TuningStore};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StudioCurvePoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StudioCurve {
    pub id: String,
    pub label: String,
    pub points: Vec<StudioCurvePoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StudioPreset {
    pub id: String,
    pub label: String,
    pub description: String,
    pub values: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StudioStateSnapshot {
    pub title: String,
    pub generation: u64,
    pub descriptors: Vec<TuningParamDescriptor>,
    pub tuning: TuningStore,
    pub curves: Vec<StudioCurve>,
    pub presets: Vec<StudioPreset>,
    pub active_preset: String,
    pub reports: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StudioWsMessage {
    GetState,
    SetParam {
        group: String,
        key: String,
        value: serde_json::Value,
    },
    UpdateCurve {
        id: String,
        points: Vec<StudioCurvePoint>,
    },
    ApplyPreset {
        preset_id: String,
    },
    StateSnapshot {
        state: StudioStateSnapshot,
    },
    ParamUpdated {
        generation: u64,
        group: String,
        key: String,
        value: serde_json::Value,
    },
    CurveUpdated {
        generation: u64,
        id: String,
        points: Vec<StudioCurvePoint>,
    },
    PresetApplied {
        generation: u64,
        preset_id: String,
        tuning: TuningStore,
    },
    Error {
        message: String,
    },
}

/// Non-blocking HTTP + RFC 6455 WebSocket live tuning studio server.
pub struct StudioServer {
    local_addr: SocketAddr,
    state: Arc<Mutex<StudioStateSnapshot>>,
    bridge: HotReloadBridge,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl StudioServer {
    pub fn bind(
        addr: &str,
        initial_state: StudioStateSnapshot,
        html_page: String,
        bridge: HotReloadBridge,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        let local_addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let state = Arc::new(Mutex::new(initial_state));
        let shutdown = Arc::new(AtomicBool::new(false));
        let html = Arc::new(html_page);

        let st = Arc::clone(&state);
        let br = bridge.clone();
        let stop = Arc::clone(&shutdown);
        let worker = thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let st_c = Arc::clone(&st);
                        let br_c = br.clone();
                        let html_c = Arc::clone(&html);
                        let stop_c = Arc::clone(&stop);
                        thread::spawn(move || {
                            let _ = handle_connection(stream, st_c, br_c, html_c, stop_c);
                        });
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        });

        Ok(Self {
            local_addr,
            state,
            bridge,
            shutdown,
            worker: Some(worker),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn state_snapshot(&self) -> StudioStateSnapshot {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn apply_client_message(&self, msg: StudioWsMessage) -> StudioWsMessage {
        apply_message_to_state(&self.state, &self.bridge, msg)
    }
}

impl Drop for StudioServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn apply_message_to_state(
    state_lock: &Arc<Mutex<StudioStateSnapshot>>,
    bridge: &HotReloadBridge,
    msg: StudioWsMessage,
) -> StudioWsMessage {
    let mut state = state_lock.lock().unwrap_or_else(|e| e.into_inner());
    match msg {
        StudioWsMessage::GetState => StudioWsMessage::StateSnapshot {
            state: state.clone(),
        },
        StudioWsMessage::SetParam { group, key, value } => {
            state.tuning.set(group.clone(), key.clone(), value.clone());
            state.generation = state.generation.max(state.tuning.generation());
            if state.generation == 0 {
                state.generation = 1;
            }
            let logical = format!("studio/tuning/{group}/{key}");
            let payload = serde_json::to_vec(&value).unwrap_or_default();
            let hash = blake3::hash(&payload).to_hex().to_string();
            bridge.publish(logical, "tuning", hash, "");
            StudioWsMessage::ParamUpdated {
                generation: state.generation,
                group,
                key,
                value,
            }
        }
        StudioWsMessage::UpdateCurve { id, mut points } => {
            points.sort_by(|a, b| a.x.total_cmp(&b.x));
            for p in &mut points {
                p.x = p.x.clamp(0.0, 1.0);
                p.y = p.y.clamp(0.0, 2.0);
            }
            if let Some(curve) = state.curves.iter_mut().find(|c| c.id == id) {
                curve.points = points.clone();
            } else {
                return StudioWsMessage::Error {
                    message: format!("unknown curve '{id}'"),
                };
            }
            state.generation = state.generation.wrapping_add(1);
            let logical = format!("studio/curve/{id}");
            let payload = serde_json::to_vec(&points).unwrap_or_default();
            let hash = blake3::hash(&payload).to_hex().to_string();
            bridge.publish(logical, "curve", hash, "");
            StudioWsMessage::CurveUpdated {
                generation: state.generation,
                id,
                points,
            }
        }
        StudioWsMessage::ApplyPreset { preset_id } => {
            let Some(preset) = state.presets.iter().find(|p| p.id == preset_id).cloned() else {
                return StudioWsMessage::Error {
                    message: format!("unknown preset '{preset_id}'"),
                };
            };
            for (group, entries) in &preset.values {
                for (key, value) in entries {
                    state.tuning.set(group.clone(), key.clone(), value.clone());
                }
            }
            state.active_preset = preset_id.clone();
            state.generation = state
                .generation
                .wrapping_add(1)
                .max(state.tuning.generation());
            let logical = format!("studio/preset/{preset_id}");
            let payload = serde_json::to_vec(&preset.values).unwrap_or_default();
            let hash = blake3::hash(&payload).to_hex().to_string();
            bridge.publish(logical, "preset", hash, "");
            StudioWsMessage::PresetApplied {
                generation: state.generation,
                preset_id,
                tuning: state.tuning.clone(),
            }
        }
        other => StudioWsMessage::Error {
            message: format!("unexpected client message: {other:?}"),
        },
    }
}

fn handle_connection(
    mut stream: TcpStream,
    state: Arc<Mutex<StudioStateSnapshot>>,
    bridge: HotReloadBridge,
    html: Arc<String>,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/");

    let mut is_ws = false;
    let mut ws_key: Option<String> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("upgrade") && val.eq_ignore_ascii_case("websocket") {
                is_ws = true;
            } else if key.eq_ignore_ascii_case("sec-websocket-key") {
                ws_key = Some(val.to_owned());
            }
        }
    }

    if path == "/ws" && is_ws {
        let Some(key) = ws_key else {
            return write_http(&mut stream, "400 Bad Request", "text/plain", b"missing key");
        };
        let accept = websocket_accept_key(&key);
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(resp.as_bytes())?;
        stream.flush()?;

        let snapshot = StudioWsMessage::StateSnapshot {
            state: state.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        };
        let initial_json = serde_json::to_vec(&snapshot).unwrap_or_default();
        write_ws_frame(&mut stream, 0x1, &initial_json, false)?;

        while !stop.load(Ordering::Acquire) {
            match read_ws_frame(&mut reader) {
                Ok(Some(frame)) => match frame.opcode {
                    0x1 => {
                        let reply = match serde_json::from_slice::<StudioWsMessage>(&frame.payload)
                        {
                            Ok(msg) => apply_message_to_state(&state, &bridge, msg),
                            Err(err) => StudioWsMessage::Error {
                                message: format!("invalid ws json: {err}"),
                            },
                        };
                        let out = serde_json::to_vec(&reply).unwrap_or_default();
                        write_ws_frame(&mut stream, 0x1, &out, false)?;
                    }
                    0x9 => write_ws_frame(&mut stream, 0xA, &frame.payload, false)?,
                    0x8 => {
                        let _ = write_ws_frame(&mut stream, 0x8, &[], false);
                        break;
                    }
                    _ => {}
                },
                Ok(None) => break,
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
        return Ok(());
    }

    match path {
        "/api/state" => {
            let body = serde_json::to_vec(&*state.lock().unwrap_or_else(|e| e.into_inner()))
                .unwrap_or_default();
            write_http(&mut stream, "200 OK", "application/json", &body)
        }
        "/" | "/index.html" => write_http(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            html.as_bytes(),
        ),
        _ => write_http(&mut stream, "404 Not Found", "text/plain", b"not found"),
    }
}

fn write_http(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio_ws::ws_client_connect;

    #[test]
    fn studio_websocket_roundtrip_sliders_curves_and_ab_preset_switch() {
        let mut preset_a = BTreeMap::new();
        preset_a
            .entry("economy".to_owned())
            .or_insert_with(BTreeMap::new)
            .insert("scarcity_slope".to_owned(), serde_json::json!(0.18));
        let mut preset_b = BTreeMap::new();
        preset_b
            .entry("economy".to_owned())
            .or_insert_with(BTreeMap::new)
            .insert("scarcity_slope".to_owned(), serde_json::json!(0.55));

        let init = StudioStateSnapshot {
            title: "Test Studio".to_owned(),
            generation: 0,
            descriptors: vec![TuningParamDescriptor {
                group: "economy".to_owned(),
                key: "scarcity_slope".to_owned(),
                default_value: serde_json::json!(0.18),
                min_value: Some(0.05),
                max_value: Some(1.0),
                description: "Market scarcity elasticity".to_owned(),
            }],
            tuning: TuningStore::new(),
            curves: vec![StudioCurve {
                id: "aggression".to_owned(),
                label: "AI Aggression".to_owned(),
                points: vec![
                    StudioCurvePoint { x: 0.0, y: 0.2 },
                    StudioCurvePoint { x: 1.0, y: 0.9 },
                ],
            }],
            presets: vec![
                StudioPreset {
                    id: "a".to_owned(),
                    label: "Preset A".to_owned(),
                    description: "Standard".to_owned(),
                    values: preset_a,
                },
                StudioPreset {
                    id: "b".to_owned(),
                    label: "Preset B".to_owned(),
                    description: "Intense".to_owned(),
                    values: preset_b,
                },
            ],
            active_preset: "a".to_owned(),
            reports: serde_json::json!({}),
        };

        let bridge = HotReloadBridge::new();
        let server = StudioServer::bind(
            "127.0.0.1:0",
            init,
            "<h1>ok</h1>".to_owned(),
            bridge.clone(),
        )
        .expect("bind studio server");

        // Verify HTTP /api/state
        let mut http = TcpStream::connect(server.local_addr()).unwrap();
        http.write_all(b"GET /api/state HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut body = String::new();
        let _ = io::Read::read_to_string(&mut http, &mut body);
        assert!(body.contains("200 OK") && body.contains("Test Studio"));

        // Verify RFC 6455 WebSocket roundtrip
        let mut ws = ws_client_connect(server.local_addr(), "/ws").unwrap();
        let mut rdr = BufReader::new(ws.try_clone().unwrap());
        let first = read_ws_frame(&mut rdr).unwrap().unwrap();
        let snap: StudioWsMessage = serde_json::from_slice(&first.payload).unwrap();
        assert!(matches!(snap, StudioWsMessage::StateSnapshot { .. }));

        for msg in [
            StudioWsMessage::SetParam {
                group: "economy".to_owned(),
                key: "scarcity_slope".to_owned(),
                value: serde_json::json!(0.42),
            },
            StudioWsMessage::UpdateCurve {
                id: "aggression".to_owned(),
                points: vec![
                    StudioCurvePoint { x: 0.0, y: 0.1 },
                    StudioCurvePoint { x: 0.5, y: 0.7 },
                    StudioCurvePoint { x: 1.0, y: 1.2 },
                ],
            },
            StudioWsMessage::ApplyPreset {
                preset_id: "b".to_owned(),
            },
        ] {
            let payload = serde_json::to_vec(&msg).unwrap();
            write_ws_frame(&mut ws, 0x1, &payload, true).unwrap();
            let reply_frame = read_ws_frame(&mut rdr).unwrap().unwrap();
            let reply: StudioWsMessage = serde_json::from_slice(&reply_frame.payload).unwrap();
            assert!(
                !matches!(reply, StudioWsMessage::Error { .. }),
                "unexpected ws error: {reply:?}"
            );
        }

        let events = bridge.drain_events();
        assert_eq!(events.len(), 3);
        let final_state = server.state_snapshot();
        assert_eq!(final_state.active_preset, "b");
        assert!(final_state.generation >= 3);
    }
}
