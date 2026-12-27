//! `game_next` application shell implementing `engine_runtime::RuntimeApp` (`Phase 6`).

use crate::domain::FrontierCatalog;
use crate::domain::sim::FrontierSim;
use core_ids::AssetGuid;
use core_schema::{HotReloadEvent, RenderFramePacket, TuningStore};
use engine_pipeline::cook_shd::{compile_default_static_pbr, compile_lookdev_postfx};
use engine_render::{
    MaterialParams, OffscreenFrameResult, VkRenderer, build_procedural_box_mesh,
    build_procedural_checker_texture, build_procedural_cylinder_mesh,
    build_procedural_hammer_fighter_mesh, load_dds_texture,
};
use engine_runtime::{
    InputEvent, LocalFsProvider, PlaytestWatchdog, RunSummary, RuntimeApp, RuntimeError,
    RuntimeKey, ShutdownController, ShutdownReason, WatchdogFrameSample, WatchdogThresholds,
};
use std::path::PathBuf;

pub struct GameNextApp {
    pub sim: FrontierSim,
    pub watchdog: PlaytestWatchdog,
    pub custom_texture_root: Option<PathBuf>,
    pub custom_texture_rel: Option<String>,
    pub shaders_root: PathBuf,
    pub last_png: Vec<u8>,
    pub last_width: u32,
    pub last_height: u32,
    pub hot_reload_count: u64,
    pub custom_texture_loaded: bool,
    pub last_summary: Option<RunSummary>,
}

impl GameNextApp {
    pub fn new(
        catalog: FrontierCatalog,
        tuning: TuningStore,
        seed: u64,
        shaders_root: PathBuf,
        custom_texture_root: Option<PathBuf>,
        custom_texture_rel: Option<String>,
    ) -> Self {
        Self {
            sim: FrontierSim::new(catalog, tuning, seed),
            watchdog: PlaytestWatchdog::new(WatchdogThresholds::default()),
            custom_texture_root,
            custom_texture_rel,
            shaders_root,
            last_png: Vec::new(),
            last_width: 0,
            last_height: 0,
            hot_reload_count: 0,
            custom_texture_loaded: false,
            last_summary: None,
        }
    }
}

impl RuntimeApp for GameNextApp {
    fn on_init(&mut self, renderer: &mut VkRenderer) -> Result<(), RuntimeError> {
        let postfx_cs = compile_lookdev_postfx(&self.shaders_root)
            .map_err(|e| RuntimeError::App(format!("compile_lookdev_postfx: {e}")))?;
        let _ = compile_default_static_pbr(&self.shaders_root)
            .map_err(|e| RuntimeError::App(format!("compile_default_static_pbr: {e}")))?;
        renderer.attach_lookdev_postfx(&postfx_cs.spirv_words, &postfx_cs.entry_point)?;

        let explorer_mesh = AssetGuid::from_logical_path("proc/frontier_explorer");
        let explorer_mat = AssetGuid::from_logical_path("mat/frontier_explorer");
        let merchant_mesh = AssetGuid::from_logical_path("proc/hearth_merchant");
        let merchant_mat = AssetGuid::from_logical_path("mat/hearth_merchant");
        let guardian_mesh = AssetGuid::from_logical_path("proc/ruin_guardian");
        let guardian_mat = AssetGuid::from_logical_path("mat/ruin_guardian");
        let obelisk_mesh = AssetGuid::from_logical_path("proc/sunstone_obelisk");
        let obelisk_mat = AssetGuid::from_logical_path("mat/sunstone_obelisk");
        let obelisk_tex_guid = AssetGuid::from_logical_path("tex/sunstone_relic_base");

        renderer.register_mesh(
            explorer_mesh,
            &build_procedural_hammer_fighter_mesh([0.45, 0.95, 0.45]),
        )?;
        renderer.register_mesh(
            merchant_mesh,
            &build_procedural_box_mesh([0.48, 0.88, 0.48], 0.88),
        )?;
        renderer.register_mesh(
            guardian_mesh,
            &build_procedural_hammer_fighter_mesh([0.72, 1.38, 0.72]),
        )?;
        renderer.register_mesh(
            obelisk_mesh,
            &build_procedural_cylinder_mesh(0.55, 3.2, 1.6, 12),
        )?;

        let mut loaded_tex = None;
        if let (Some(root), Some(rel)) = (&self.custom_texture_root, &self.custom_texture_rel) {
            let mut vfs = LocalFsProvider::new();
            vfs.add_root(root);
            if let Ok(tex) = load_dds_texture(&vfs, rel, true) {
                renderer.register_texture(obelisk_tex_guid, &tex)?;
                loaded_tex = Some(obelisk_tex_guid);
                self.custom_texture_loaded = true;
            }
        }
        if loaded_tex.is_none() {
            let checker =
                build_procedural_checker_texture(64, 8, [238, 192, 72, 255], [142, 86, 36, 255]);
            renderer.register_texture(obelisk_tex_guid, &checker)?;
            loaded_tex = Some(obelisk_tex_guid);
        }

        renderer.register_material(
            explorer_mat,
            MaterialParams {
                base_color_factor: [0.32, 0.62, 0.92, 1.0],
                roughness: 0.42,
                metallic: 0.55,
                ambient_strength: 1.0,
            },
            None,
        )?;
        renderer.register_material(
            merchant_mat,
            MaterialParams {
                base_color_factor: [0.36, 0.76, 0.48, 1.0],
                roughness: 0.65,
                metallic: 0.10,
                ambient_strength: 1.0,
            },
            None,
        )?;
        renderer.register_material(
            guardian_mat,
            MaterialParams {
                base_color_factor: [0.72, 0.24, 0.26, 1.0],
                roughness: 0.50,
                metallic: 0.45,
                ambient_strength: 1.0,
            },
            None,
        )?;
        renderer.register_material(
            obelisk_mat,
            MaterialParams {
                base_color_factor: [0.96, 0.80, 0.36, 1.0],
                roughness: 0.28,
                metallic: 0.78,
                ambient_strength: 1.2,
            },
            loaded_tex,
        )?;
        Ok(())
    }

    fn on_input(&mut self, event: InputEvent, shutdown: &ShutdownController) {
        if let InputEvent::Key {
            key: RuntimeKey::Escape | RuntimeKey::Q,
            pressed: true,
        } = event
        {
            shutdown.request(ShutdownReason::UserEscape);
        }
    }

    fn on_hot_reload(&mut self, _event: &HotReloadEvent, _renderer: &mut VkRenderer) {
        self.hot_reload_count += 1;
    }

    fn on_fixed_tick(&mut self, _dt_sec: f32, aspect: f32, _shutdown: &ShutdownController) {
        self.sim.world.camera_mut().aspect = aspect;
        let _ = self.sim.step_tick(None);
    }

    fn extract_frame(&self, alpha: f32) -> RenderFramePacket {
        self.sim.extract_render_packet(alpha)
    }

    fn on_frame_rendered(&mut self, offscreen: Option<OffscreenFrameResult>) {
        if let Some(frame) = offscreen {
            let pkt = self.sim.extract_render_packet(1.0);
            let actor_positions: Vec<[f32; 3]> = pkt
                .opaque_draws
                .iter()
                .map(|d| {
                    [
                        d.world_matrix[3][0],
                        d.world_matrix[3][1],
                        d.world_matrix[3][2],
                    ]
                })
                .collect();
            self.watchdog.observe(&WatchdogFrameSample {
                tick: pkt.tick,
                actor_positions,
                vvl_errors: frame.telemetry.validation_error_count,
                vvl_warnings: frame.telemetry.validation_warning_count,
                transfer_stall_ms: 0.0,
                ram_backpressure_violations: 0,
                floor_fall_count: 0,
            });
            self.last_width = frame.telemetry.width;
            self.last_height = frame.telemetry.height;
            self.last_png = frame.png_bytes;
        }
    }

    fn on_shutdown(&mut self, summary: &RunSummary) {
        self.last_summary = Some(summary.clone());
    }
}
