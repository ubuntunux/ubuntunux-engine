//! Optional `PipelinedTwoFrameRing` multithreaded execution mode (`Phase 9-C`).
//! Decouples `Sim Thread` (Tick N+1) from `Render Thread` (Packet N) via a bounded
//! lock-free `TwoFrameRenderRing` (`crossbeam_channel::bounded(2)`, zero shared `Mutex`).

use crate::platform::TwoFrameRenderRing;
use crate::runner_types::{LoopConfig, RuntimeError};
use core_schema::RenderFramePacket;
use crossbeam_channel::{RecvTimeoutError, SendTimeoutError};
use engine_render::{ShaderBinaryPair, VkRenderer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Telemetry returned by a `PipelinedTwoFrameRing` execution run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PipelinedRingReport {
    pub frames_rendered: u64,
    pub ticks_simulated: u64,
    pub packets_submitted: u64,
    pub packets_dropped: u64,
    pub deadlocks: u32,
    pub total_gpu_ms: f64,
    pub avg_gpu_ms: f64,
    pub vvl_errors: u32,
    pub vvl_warnings: u32,
    pub device_name: String,
}

/// Runs `total_frames` with `Sim Thread` feeding a lock-free `TwoFrameRenderRing`
/// consumed by a dedicated Vulkan 1.3 `Render Thread` with deadlock timeout protection.
pub fn run_pipelined_two_frame_ring<InitFn, SimFn>(
    config: &LoopConfig,
    shaders: ShaderBinaryPair,
    total_frames: u64,
    init_renderer: InitFn,
    mut sim_tick_and_extract: SimFn,
) -> Result<PipelinedRingReport, RuntimeError>
where
    InitFn: FnOnce(&mut VkRenderer) -> Result<(), RuntimeError> + Send + 'static,
    SimFn: FnMut(u64, f32, f32) -> RenderFramePacket,
{
    let ring = TwoFrameRenderRing::new();
    let (tx, rx) = ring.into_endpoints();
    let render_cfg = config.renderer.clone();
    let timeout = Duration::from_secs(5);

    let render_handle = std::thread::Builder::new()
        .name("ubuntunux-render-ring".to_owned())
        .spawn(
            move || -> Result<(u64, f64, u32, u32, u32, String), RuntimeError> {
                let mut renderer = VkRenderer::new_headless(&render_cfg, &shaders)?;
                let device_name = renderer.device_name().to_owned();
                if let Err(err) = init_renderer(&mut renderer) {
                    renderer.shutdown();
                    return Err(err);
                }
                let mut rendered = 0u64;
                let mut gpu_ms_sum = 0.0f64;
                let mut deadlocks = 0u32;
                loop {
                    match rx.recv_timeout(timeout) {
                        Ok(pkt) => {
                            let (_, res) = renderer.render_offscreen_lookdev(&pkt)?;
                            gpu_ms_sum += res.telemetry.total_gpu_ms;
                            rendered += 1;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            deadlocks += 1;
                            break;
                        }
                    }
                }
                let (vvl_errors, vvl_warnings) = renderer.validation_counts();
                renderer.shutdown();
                Ok((
                    rendered,
                    gpu_ms_sum,
                    vvl_errors,
                    vvl_warnings,
                    deadlocks,
                    device_name,
                ))
            },
        )
        .map_err(|e| RuntimeError::App(format!("failed to spawn render thread: {e}")))?;

    let aspect = (config.renderer.width.max(1) as f32) / (config.renderer.height.max(1) as f32);
    let dt_sec = config.fixed_dt_sec as f32;
    let mut ticks_simulated = 0u64;
    let mut packets_submitted = 0u64;
    let mut packets_dropped = 0u64;
    let mut sim_deadlocks = 0u32;

    for tick in 0..total_frames {
        let pkt = sim_tick_and_extract(tick, dt_sec, aspect);
        ticks_simulated += 1;
        match tx.send_timeout(pkt, timeout) {
            Ok(()) => packets_submitted += 1,
            Err(SendTimeoutError::Timeout(_)) => {
                sim_deadlocks += 1;
                break;
            }
            Err(SendTimeoutError::Disconnected(_)) => {
                packets_dropped += 1;
                break;
            }
        }
    }
    drop(tx);

    let (frames_rendered, total_gpu_ms, vvl_errors, vvl_warnings, render_deadlocks, device_name) =
        render_handle
            .join()
            .map_err(|_| RuntimeError::App("render thread panicked".to_owned()))??;
    let avg_gpu_ms = if frames_rendered > 0 {
        total_gpu_ms / frames_rendered as f64
    } else {
        0.0
    };
    Ok(PipelinedRingReport {
        frames_rendered,
        ticks_simulated,
        packets_submitted,
        packets_dropped,
        deadlocks: sim_deadlocks + render_deadlocks,
        total_gpu_ms,
        avg_gpu_ms,
        vvl_errors,
        vvl_warnings,
        device_name,
    })
}
