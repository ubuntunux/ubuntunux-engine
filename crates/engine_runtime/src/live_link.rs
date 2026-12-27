//! Blender <-> Engine Live-Link newline-delimited JSON TCP server (`Phase 4`).
//!
//! Strictly `unsafe_code = "forbid"`. Forwards incoming updates into [`HotReloadBridge`]
//! so the running preview window updates immediately without restarting.

use crate::bridge::HotReloadBridge;
use crossbeam_channel::{Receiver, Sender, unbounded};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveLinkMessage {
    ObjectTransformUpdate {
        name: String,
        position: [f32; 3],
        #[serde(default)]
        rotation_euler: [f32; 3],
    },
    LightUpdate {
        name: String,
        color_rgb: [f32; 3],
        intensity: f32,
    },
    FxParamUpdate {
        fx_id: String,
        param: String,
        value: f32,
    },
    AssetExported {
        logical_path: String,
        absolute_path: String,
        content_blake3: String,
    },
}

impl LiveLinkMessage {
    fn logical_path(&self) -> String {
        match self {
            Self::ObjectTransformUpdate { name, .. } => format!("livelink/object/{name}"),
            Self::LightUpdate { name, .. } => format!("livelink/light/{name}"),
            Self::FxParamUpdate { fx_id, param, .. } => format!("livelink/fx/{fx_id}/{param}"),
            Self::AssetExported { logical_path, .. } => logical_path.clone(),
        }
    }

    fn extension(&self) -> &'static str {
        match self {
            Self::ObjectTransformUpdate { .. } => "transform",
            Self::LightUpdate { .. } => "light",
            Self::FxParamUpdate { .. } => "fx",
            Self::AssetExported { logical_path, .. } => {
                if logical_path.ends_with(".gltf") {
                    "gltf"
                } else if logical_path.ends_with(".scene") {
                    "scene"
                } else {
                    "asset"
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveLinkAck {
    pub ok: bool,
    pub sequence: u64,
    pub received_count: u64,
    pub server_processing_us: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Non-blocking TCP server bridging Blender Live-Link updates to [`HotReloadBridge`].
pub struct LiveLinkServer {
    local_addr: SocketAddr,
    rx: Receiver<LiveLinkMessage>,
    received_count: Arc<AtomicU64>,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl LiveLinkServer {
    #[allow(clippy::disallowed_methods)]
    pub fn bind(addr: &str, bridge: HotReloadBridge) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        let local_addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let (tx, rx): (Sender<LiveLinkMessage>, Receiver<LiveLinkMessage>) = unbounded();
        let received_count = Arc::new(AtomicU64::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));

        let recv_c = Arc::clone(&received_count);
        let stop = Arc::clone(&shutdown);
        let worker = thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                        let t0 = std::time::Instant::now();
                        let mut reader = BufReader::new(stream.try_clone().unwrap_or(stream));
                        let mut line = String::new();
                        let ack = match reader.read_line(&mut line) {
                            Ok(0) => continue,
                            Ok(_) => match serde_json::from_str::<LiveLinkMessage>(line.trim()) {
                                Ok(msg) => {
                                    let count = recv_c.fetch_add(1, Ordering::Relaxed) + 1;
                                    let abs = match &msg {
                                        LiveLinkMessage::AssetExported {
                                            absolute_path, ..
                                        } => absolute_path.clone(),
                                        _ => String::new(),
                                    };
                                    let hash = match &msg {
                                        LiveLinkMessage::AssetExported {
                                            content_blake3, ..
                                        } => content_blake3.clone(),
                                        _ => blake3::hash(line.as_bytes()).to_hex().to_string(),
                                    };
                                    let seq = bridge.publish(
                                        msg.logical_path(),
                                        msg.extension(),
                                        hash,
                                        abs,
                                    );
                                    let _ = tx.send(msg);
                                    LiveLinkAck {
                                        ok: true,
                                        sequence: seq,
                                        received_count: count,
                                        server_processing_us: t0.elapsed().as_micros() as u64,
                                        error: None,
                                    }
                                }
                                Err(err) => LiveLinkAck {
                                    ok: false,
                                    sequence: 0,
                                    received_count: recv_c.load(Ordering::Relaxed),
                                    server_processing_us: t0.elapsed().as_micros() as u64,
                                    error: Some(err.to_string()),
                                },
                            },
                            Err(err) => LiveLinkAck {
                                ok: false,
                                sequence: 0,
                                received_count: recv_c.load(Ordering::Relaxed),
                                server_processing_us: t0.elapsed().as_micros() as u64,
                                error: Some(err.to_string()),
                            },
                        };
                        let mut writer = reader.into_inner();
                        if let Ok(json) = serde_json::to_string(&ack) {
                            let _ = writer.write_all(json.as_bytes());
                            let _ = writer.write_all(b"\n");
                            let _ = writer.flush();
                        }
                    }
                    Err(ref err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            local_addr,
            rx,
            received_count,
            shutdown,
            worker: Some(worker),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn received_count(&self) -> u64 {
        self.received_count.load(Ordering::Relaxed)
    }

    pub fn drain_messages(&self) -> Vec<LiveLinkMessage> {
        let mut out = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            out.push(msg);
        }
        out
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LiveLinkServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    #[allow(clippy::disallowed_methods)]
    fn livelink_tcp_forwards_updates_to_hot_reload_bridge_under_50ms() {
        let bridge = HotReloadBridge::new();
        let mut server = LiveLinkServer::bind("127.0.0.1:0", bridge.clone()).unwrap();
        let addr = server.local_addr();

        let t0 = std::time::Instant::now();
        let mut sock = TcpStream::connect(addr).unwrap();
        let msg = serde_json::json!({
            "kind": "object_transform_update",
            "name": "golden_hammer",
            "position": [1.0, 2.0, 3.0]
        });
        writeln!(sock, "{msg}").unwrap();
        sock.flush().unwrap();

        let mut ack_line = String::new();
        BufReader::new(sock).read_line(&mut ack_line).unwrap();
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ack: LiveLinkAck = serde_json::from_str(ack_line.trim()).unwrap();
        assert!(ack.ok, "ack failed: {ack:?}");
        assert!(elapsed_ms < 50.0, "latency too high: {elapsed_ms} ms");

        let events = bridge.drain_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].logical_path, "livelink/object/golden_hammer");
        let msgs = server.drain_messages();
        assert_eq!(msgs.len(), 1);
        server.shutdown();
    }
}
