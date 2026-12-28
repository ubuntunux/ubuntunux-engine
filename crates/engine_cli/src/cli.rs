use crate::asset_db_cmd;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "engine_cli",
    about = "ubuntunux-engine unified CLI for schema dumps, deterministic headless simulation, and fixture inspection"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Dump JSON Schemas derived from `core_schema` protocol types.
    DumpSchemas {
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        pretty: bool,
    },
    /// Run a deterministic headless simulation and emit telemetry JSON.
    HeadlessSim {
        #[arg(long, default_value_t = 20_261_227)]
        seed: u64,
        #[arg(long, default_value_t = 50)]
        actors: usize,
        #[arg(long, default_value_t = 10_000)]
        ticks: u32,
        #[arg(long)]
        commands_file: Option<PathBuf>,
        #[arg(long)]
        verify_determinism: bool,
        #[arg(long)]
        dump_frame_packet: bool,
    },
    /// Perform a strictly read-only scan over an asset resources directory.
    InspectFixtures {
        #[arg(long, default_value = "/mnt/Workspace/StoneAge/resources")]
        resources_dir: PathBuf,
    },
    /// Content-addressed Asset DB scan, multi-hop impact dry-run, rollback, and signed UBPK packing.
    AssetDb {
        #[command(subcommand)]
        action: asset_db_cmd::AssetDbCommand,
    },
    /// Inspect, scan, validate, and resolve the engine/game `asset_layer.json` overlay stack.
    AssetLayers {
        #[arg(long, default_value = ".")]
        project_root: PathBuf,
        #[arg(long = "prefix")]
        prefixes: Vec<String>,
        #[arg(long = "resolve")]
        resolve_paths: Vec<String>,
        #[arg(long)]
        out_json: Option<PathBuf>,
        #[arg(long)]
        strict: bool,
    },
    /// Audit PBR ranges, pack optional ORM, and cook PNG/pack.json to Mip-Tail-First DDS.
    CookTex {
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        out_dds: PathBuf,
        #[arg(long, default_value = "albedo")]
        usage: String,
        #[arg(long, default_value = "auto")]
        format: String,
        #[arg(long)]
        srgb: bool,
        #[arg(long)]
        orm_pack: bool,
    },
    /// Cook a hybrid Foley + SuperCollider `.scd` NRT `.bank` recipe into normalized Ogg + telemetry JSON.
    CookAudio {
        #[arg(long)]
        bank_spec: PathBuf,
        #[arg(long)]
        out_dir: PathBuf,
    },
    /// Run the stdio JSON-RPC 2.0 MCP asset factory server (or call one tool directly).
    McpAsset {
        #[arg(long)]
        call_tool: Option<String>,
        #[arg(long)]
        args_json: Option<String>,
    },
    /// Build a self-contained 4-view web Data Atlas HTML (and optionally serve locally).
    Atlas {
        #[arg(long, default_value = ".")]
        project_root: PathBuf,
        #[arg(long, default_value = "tmp/latest/data_atlas.html")]
        out_html: PathBuf,
        #[arg(long)]
        bundle_json: Option<PathBuf>,
        #[arg(long)]
        filmstrip_png: Option<PathBuf>,
        #[arg(long)]
        filmstrip_json: Option<PathBuf>,
        #[arg(long)]
        catalog_file: Option<PathBuf>,
        #[arg(long)]
        sim_balance_json: Option<PathBuf>,
        #[arg(long)]
        fun_proxy_json: Option<PathBuf>,
        #[arg(long)]
        serve: bool,
        #[arg(long, default_value_t = 8765)]
        port: u16,
    },
    /// Run 1,000+ parallel Monte Carlo combat/survival balance simulations.
    SimBalance {
        #[arg(long, default_value_t = 1000)]
        runs: usize,
        #[arg(long, default_value_t = 20_261_227)]
        seed: u64,
        #[arg(long)]
        out_json: Option<PathBuf>,
    },
    /// Run a GPU-0% deterministic soak benchmark across `N` NPCs × `T` ticks.
    NpcSoak {
        #[arg(long, default_value_t = 50)]
        npcs: usize,
        #[arg(long, default_value_t = 100_000)]
        ticks: u32,
        #[arg(long, default_value_t = 20_261_227)]
        seed: u64,
        #[arg(long)]
        verify_determinism: bool,
    },
    /// Replay a `ReplayBundle` and inspect exact 1-tick component diffs (`ADR-011`).
    ReplayDebug {
        #[arg(long, default_value_t = 8)]
        start_tick: u64,
        #[arg(long, default_value_t = 16)]
        end_tick: u64,
        #[arg(long, default_value_t = 12)]
        inject_bug_tick: u64,
        #[arg(long)]
        out_json: Option<PathBuf>,
    },
    /// Capture a `3×4` TemporalFilmstrip contact-sheet PNG with optional debug AOV overlays.
    CaptureFilmstrip {
        #[arg(long, default_value = "tmp/latest/engine_filmstrip.png")]
        out_png: PathBuf,
        #[arg(long)]
        out_json: Option<PathBuf>,
        #[arg(long, default_value = "wireframe_bbox")]
        aov: String,
        #[arg(long, default_value_t = 320)]
        tile_width: u32,
        #[arg(long, default_value_t = 180)]
        tile_height: u32,
    },
    /// Verify dual-frontend (Slang + GLSL) SPIR-V compilation and `spirq` reflection.
    CheckShaders {
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
    },
    /// Compile Slang/GLSL shader(s) to portable `.spv` + `.reflect.json` sidecar files.
    CookShd {
        #[arg(long)]
        source: Option<PathBuf>,
        #[arg(long)]
        suite_dir: Option<PathBuf>,
        #[arg(long)]
        out_spv: Option<PathBuf>,
        #[arg(long)]
        out_reflect: Option<PathBuf>,
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[arg(long)]
        stage: Option<String>,
        #[arg(long)]
        entry_point: Option<String>,
    },
    /// Run Phase 3 multi-pass Vulkan Look-Dev, RenderGraph, LOD/HLOD/Impostor & SSIM benchmarks.
    Phase3Bench {
        #[arg(long, default_value = "/mnt/Workspace/StoneAge/resources")]
        resources_dir: PathBuf,
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
        #[arg(long, default_value_t = 640)]
        width: u32,
        #[arg(long, default_value_t = 360)]
        height: u32,
        #[arg(long, default_value = "tmp/latest/gh_p3_engine")]
        out_dir: PathBuf,
    },
    /// Normalize a raw mesh via Blender 5.3.1 & render a 4-view 1.75m turnaround sheet.
    IngestRaw {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        out_gltf: PathBuf,
        #[arg(long, default_value_t = 1.75)]
        target_height_m: f32,
        #[arg(long, default_value_t = 12000)]
        max_triangles: u32,
        #[arg(long, default_value = "tmp/latest/ingest_turnaround.png")]
        out_sheet_png: PathBuf,
        #[arg(long)]
        out_json: Option<PathBuf>,
        #[arg(long)]
        skip_blender: bool,
    },
    /// Verify Blender <-> Engine Live-Link TCP roundtrip latency across all 4 event types.
    LivelinkTest,
    /// Run Phase 5 verification: Korean font atlas, 3D .bank audio, 2-Frame Ring watchdog, 4-Lane stress & net rollback.
    Phase5Verify {
        #[arg(long, default_value = ".")]
        assets_root: PathBuf,
        #[arg(long, default_value = "tmp/latest/gh_p5_engine")]
        out_dir: PathBuf,
    },
    /// Run Phase 7-A verification: executable RenderGraph, dual-res, transient aliasing, async transfer & live AOVs.
    Phase7aVerify {
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
        #[arg(long, default_value = "tmp/latest/p7a_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 7-B verification: 14-shader suite, 1,024-instance Hi-Z Indirect + Bindless + 4-MRT G-Buffer.
    Phase7bVerify {
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
        #[arg(long, default_value = "tmp/latest/p7b_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 7-C verification: 8-shader lighting suite, Deferred Decals, Dynamic IBL, GTAO/SSR/SSGI & 128 lights.
    Phase7cVerify {
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
        #[arg(long, default_value = "tmp/latest/p7c_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 7-D verification: 11-shader Bruneton Atmosphere, 3D Froxel Fog, FFT Ocean & Water/FX.
    Phase7dVerify {
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
        #[arg(long, default_value = "tmp/latest/p7d_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 7-E verification: 10-shader TAAU+RCAS & cinematic/artistic Post-FX suite.
    Phase7eVerify {
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
        #[arg(long, default_value = "tmp/latest/p7e_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 7-F verification: native 1.0x UI/swash/Sprite2D/DebugWire overlay & VFS .scene loader.
    Phase7fVerify {
        #[arg(long)]
        project_root: Option<PathBuf>,
        #[arg(long)]
        scene_path: Option<String>,
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
        #[arg(long, default_value = "tmp/latest/p7f_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 8-A verification: Blender 5.3 rig + split shared/embedded glTF anim + Rust decoder.
    Phase8aVerify {
        #[arg(long, default_value = "tmp/latest/p8a_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 8-B verification: 10,000-tick deterministic `sim_kits::anim` + 3x4 pose filmstrip.
    Phase8bVerify {
        #[arg(long, default_value = "tmp/latest/p8b_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 8-C verification: SAH BVH, Kinematic motor, 3D hit_query, jointed ragdoll & DebugWire.
    Phase8cVerify {
        #[arg(long, default_value = "tmp/latest/p8c_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 9-A verification: 50 agents x 20,000 ticks action/AI/nav/spawn/camera determinism.
    Phase9aVerify {
        #[arg(long, default_value = "tmp/latest/p9a_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 9-B verification: CosmeticWorld GPU particles/ribbons, cpal audio, gilrs input, UI/L10n.
    Phase9bVerify {
        #[arg(long, default_value = "tmp/latest/p9b_verify")]
        out_dir: PathBuf,
    },
    /// Run Phase 9-C verification: .scenario cutscene, tolerant save/options IO, console, 2-Frame Ring.
    Phase9cVerify {
        #[arg(long, default_value = "tmp/latest/p9c_verify")]
        out_dir: PathBuf,
    },
    /// Build or serve the Phase 6 `studio_web` live WebSocket tuning studio.
    Studio {
        #[arg(long, default_value = ".")]
        project_root: PathBuf,
        #[arg(long, default_value = "tmp/latest/studio_web.html")]
        out_html: PathBuf,
        #[arg(long)]
        balance_json: Option<PathBuf>,
        #[arg(long)]
        perf_json: Option<PathBuf>,
        #[arg(long)]
        serve: bool,
        #[arg(long, default_value_t = 8770)]
        port: u16,
        #[arg(long)]
        self_test: bool,
    },
    /// Render a static glTF mesh + DDS texture offscreen with Vulkan 1.3 and emit PNG + telemetry.
    OffscreenShot {
        #[arg(long, default_value = "meshes/props/power_stone.gltf")]
        mesh: String,
        #[arg(long, default_value = "textures/props/power_stone_base.dds")]
        texture: String,
        #[arg(long, default_value = "/mnt/Workspace/StoneAge/resources")]
        resources_dir: PathBuf,
        #[arg(long)]
        shaders_dir: Option<PathBuf>,
        #[arg(long, default_value = "tmp/latest/engine_offscreen.png")]
        out_png: PathBuf,
        #[arg(long)]
        out_telemetry: Option<PathBuf>,
        #[arg(long)]
        out_bboxes: Option<PathBuf>,
        #[arg(long, default_value_t = 1280)]
        width: u32,
        #[arg(long, default_value_t = 720)]
        height: u32,
        #[arg(long, default_value_t = 10)]
        ticks: u32,
        #[arg(long)]
        no_validation: bool,
    },
}
