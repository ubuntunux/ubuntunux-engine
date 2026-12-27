//! Optional multiplayer rollback input adapter & secure data-only upload validator (`ADR-007`).
//!
//! Consumes the canonical `(Tick, PlayerId, InputFrame)` boundary from `sim_world` so
//! `quinn` QUIC / `renet` / `ggrs` transports can plug in without modifying simulation code.

use core_schema::DataOnlyLimits;
use serde::{Deserialize, Serialize};
use sim_world::InputFrame;
use std::collections::BTreeMap;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("IO error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON serialization error: {0}")]
    Json(String),
    #[error("secure upload exceeds max bytes ({actual} > {max})")]
    PayloadTooLarge { actual: usize, max: usize },
    #[error("secure upload BLAKE3 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("secure upload is not valid UTF-8 JSON: {0}")]
    InvalidJson(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetInputPacket {
    pub tick: u64,
    pub player_id: u32,
    pub input: InputFrame,
}

/// Deterministic rollback input tracker comparing predicted vs confirmed remote inputs.
#[derive(Clone, Debug, Default)]
pub struct RollbackNetAdapter {
    predicted: BTreeMap<(u64, u32), InputFrame>,
    confirmed: BTreeMap<(u64, u32), InputFrame>,
}

impl RollbackNetAdapter {
    pub fn record_predicted(&mut self, tick: u64, player_id: u32, input: InputFrame) {
        self.predicted.insert((tick, player_id), input);
    }

    /// Stores a confirmed remote packet and returns `Some(tick)` if rollback is required.
    pub fn confirm_remote(&mut self, pkt: NetInputPacket) -> Option<u64> {
        let key = (pkt.tick, pkt.player_id);
        let mismatch = self
            .predicted
            .get(&key)
            .is_some_and(|pred| pred != &pkt.input);
        self.confirmed.insert(key, pkt.input);
        if mismatch { Some(pkt.tick) } else { None }
    }

    pub fn confirmed_count(&self) -> usize {
        self.confirmed.len()
    }
}

/// Non-blocking UDP loopback peer for testing `(Tick, PlayerId, InputFrame)` transport.
pub struct UdpLoopbackPeer {
    socket: UdpSocket,
    local_addr: SocketAddr,
}

impl UdpLoopbackPeer {
    pub fn bind_localhost() -> Result<Self, NetError> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let local_addr = socket.local_addr()?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket, local_addr })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn send_input(&self, target: SocketAddr, pkt: &NetInputPacket) -> Result<(), NetError> {
        let bytes = serde_json::to_vec(pkt).map_err(|e| NetError::Json(e.to_string()))?;
        self.socket.send_to(&bytes, target)?;
        Ok(())
    }

    pub fn try_recv_input(&self) -> Result<Option<NetInputPacket>, NetError> {
        let mut buf = [0u8; 4096];
        match self.socket.recv_from(&mut buf) {
            Ok((n, _peer)) => {
                let pkt =
                    serde_json::from_slice(&buf[..n]).map_err(|e| NetError::Json(e.to_string()))?;
                Ok(Some(pkt))
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(err) => Err(NetError::Io(err)),
        }
    }
}

/// Validates cloud-save / replay / telemetry uploads strictly as data-only bounded JSON + BLAKE3.
pub fn verify_secure_upload(
    bytes: &[u8],
    expected_blake3_hex: &str,
    limits: &DataOnlyLimits,
) -> Result<(), NetError> {
    let max_bytes = limits.max_asset_bytes as usize;
    if bytes.len() > max_bytes {
        return Err(NetError::PayloadTooLarge {
            actual: bytes.len(),
            max: max_bytes,
        });
    }
    let actual_hash = blake3::hash(bytes).to_hex().to_string();
    if actual_hash != expected_blake3_hex {
        return Err(NetError::ChecksumMismatch {
            expected: expected_blake3_hex.to_owned(),
            actual: actual_hash,
        });
    }
    let _: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| NetError::InvalidJson(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_loopback_rollback_and_secure_upload_work() {
        let a = UdpLoopbackPeer::bind_localhost().unwrap();
        let b = UdpLoopbackPeer::bind_localhost().unwrap();
        let pkt = NetInputPacket {
            tick: 42,
            player_id: 1,
            input: InputFrame {
                tick: 42,
                player_id: 1,
                move_xz: [1.0, 0.0],
                aim_yaw_rad: 0.25,
                buttons: 0b0010,
            },
        };
        a.send_input(b.local_addr(), &pkt).unwrap();
        let recvd = b.try_recv_input().unwrap().expect("packet arrived");
        assert_eq!(recvd, pkt);

        let mut adapter = RollbackNetAdapter::default();
        adapter.record_predicted(
            42,
            1,
            InputFrame {
                buttons: 0,
                ..pkt.input
            },
        );
        assert_eq!(adapter.confirm_remote(recvd), Some(42));

        let payload = br#"{"save_slot":1,"gold":42}"#;
        let good_hash = blake3::hash(payload).to_hex().to_string();
        let limits = DataOnlyLimits::default();
        assert!(verify_secure_upload(payload, &good_hash, &limits).is_ok());
        assert!(matches!(
            verify_secure_upload(payload, "0000", &limits),
            Err(NetError::ChecksumMismatch { .. })
        ));
    }
}
