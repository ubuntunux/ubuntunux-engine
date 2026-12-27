# ubuntunux-engine

차기작에 즉시 투입 가능한 **AI-Native Rust 3D 게임 엔진 & MCP 리소스 제작 파이프라인** 워크스페이스입니다.

`RustEngine3D`(~6.7만 줄)와 `StoneAge`(~17.5만 줄)에 축적된 핵심 자산을 선별 이식하되, `static mut` 전역 포인터·라이프타임(`'a`) 전염·GPU-로직 결합을 제거하고 **엔진 9-크레이트(+ `game_next`) 도메인 통합 + 리소스 제작 3원화 + 웹 브라우저 `Data Atlas` + Zero-Step 자동 핫리로드 + MCP 닫힌 루프**로 재설계했습니다.

> **업스트림 동기화 원칙:** `RustEngine3D`와 `StoneAge`는 계속 변경되므로, 기능을 옮겨올 때마다 [AGENTS.md](AGENTS.md)의 **Pre-Port Upstream Re-Audit 게이트**에 따라 최신 커밋을 재분석하고 설계/구현 계획 문서를 먼저 갱신합니다. (기준선 `2026-12-27`: `RustEngine3D @ 33629d9`, `StoneAge @ 510c9432`)
>
> **실전 검증 프로젝트 (Living Testbed):** 외부 호스트 저장소 `GoldenHammer`(서브모듈 마운트)가 [상세 구현 계획서](docs/IMPLEMENTATION_PLAN.md)의 Phase 순서에 맞춰 **노드 기반 전략 캠페인 전선 시뮬레이션(동시 점령 · 보상 성장 vs 시간/인물 생존) + 결정론적 3D 액션 전투**로 본 엔진을 공동 검증합니다. 엔진 크레이트 자체는 5장르 범용 · 무전역 불변식을 유지합니다.

## 핵심 설계 축

- **리소스 제작 3원화 (`ADR-006`):**
  - **Blender 5.3 (`blender_addon_v2` + Live-Link):** `mesh`, `model`, `effect(fx)`, `game_scene`, `scenario`
  - **스키마 텍스트 + 2D + 웹 브라우저 `Data Atlas`:** `data.blend`를 폐지한 순수 JSON/TOML `game_data`, `.matinst`, 하이브리드 `.bank`(Foley + `.scd`), `l10n`, 태그 카탈로그, 2D 스프라이트/타일맵 (`tools/visualize_data.py` / `engine_cli atlas`)
  - **선언형 UI:** 검증된 `SlotMap` 2-Pass 코드/데이터 레이아웃 + Python 프로시저럴 텍스처 스크립트 유지
- **Dual Closed-Loop & 조기 핫리로드:** `engine_pipeline` + 파일 감시 자동 증분 쿠킹(`0.1~0.3s`) + `engine_runtime::bridge` 라이브 핫리로드 및 `sim-balance` 밸런스 리포트로 빠른 이터레이션을 보장합니다.
- **Zero Lifetime Infection & `#![forbid(unsafe_code)]`:** 모든 참조는 강타입 Generational Handle(`Handle<T>`, `EntityId`, `WidgetId`)과 128-bit BLAKE3 `AssetGuid`로 통일합니다.
- **Hybrid SimWorld & 결정론 멀티스레딩 (`ADR-004`, `ADR-008`):** `hecs` + `Typed World Resources` + `SlotMap` + `Sim/Cosmetic` 분리 구조와 `Sim ↔ RenderFramePacket ↔ Render` 2-Frame Ring 및 `rayon` Read-Only Gather-Apply 패턴으로 결정론(`BLAKE3`)과 병렬 성능을 동시 확보합니다.
- **Native-First 보안 스트리밍 & 멀티플레이 경계 (`ADR-007`):** Vulkan 1.3(`ash`) 기반 `VirtualAssetIo`(`rustls` TLS 1.3 + `ed25519` 서명 + `BLAKE3` 검증 + Data-Only 디코더)로 런타임 다운로드·스트리밍·업로드를 안전하게 지원하며, `(Tick, PlayerId, InputFrame)` 경계로 `quinn`/`renet`/`ggrs` 멀티플레이를 수용합니다.
- **현대적 `Clustered Forward+` & 다장르 대응 (`ADR-008`):** `Hi-Z Thin Prepass + GPU-Driven Clustered Forward+`, Froxel Volumetrics, `Camera-Relative Rendering`, 6-DoF 쿼터니언 회전, 2D `SpriteBatch`/`TileChunk`로 `RPG/FPS/RTS/2D/Flight` 장르를 모두 수용합니다.
- **Universal SPIR-V Pipeline (`ADR-002`):** 신규/월드 서피스 셰이더는 **Slang(`slangc`)**, 패스 독립형 Compute/LUT/PostFX `StoneAge` `.glsl` 셰이더는 **`glslangValidator`**로 병행 컴파일해 동일한 `spirq` 리플렉션 검증을 통과시킵니다.
- **Pure-Rust Hybrid Audio (`ADR-003`):** `kira`/`cpal` 3D 믹서 + 실음원 Foley 레이어 & SuperCollider `.scd` NRT 합성 레이어.
- **확장성 & 런타임 핫스왑 (`ADR-009`):** 고정 8페이즈 `SimPlugin`/`SimSchedule`, `BehaviorRegistry` 전략 교체, 선언형 `RenderFeature` 노드, 세대 캐시형 `TuningParam<T>`로 `dlopen` 없이도 안전하게 런타임 변경을 지원합니다.
- **스트리밍 캐시 · 4-Lane 로딩 · 무튀김 LOD (`ADR-010`):** `L3 Disk CAS` ↔ `L2 Epoch 취소/예측 큐` ↔ `L1 gpu-allocator VRAM + Mip-Tail-First DDS`, 4-Lane 비동기 로딩(바닥 안전 락), `SSE ±10%` + `STBN` 디더 크로스페이드 + `CDLOD` + `HLOD`/Octahedral Impostor.
- **진화형 NPC AI (`StoneAge @ 86d8e2d7` 6대 서브시스템):** `AgentDna`, `NeuralMemoryGraph`(8대 `AffectDrive` + `LTP`), `SelfMonitor`(원심 복사 피드백), `VolitionEvaluator`(자발적 거절/설명), 5중 융합 유틸리티 + `PlayPattern` + `Wardrobe` AI, `NpcMind` + `StoryletDirector` + 무대사 `Somatic` 계층.
- **AI 자가 플레이 · 감각/재미 · 시간 여행 디버깅 (`ADR-011`):** Black-Box `FlightRecorder` + `replay-debug` 1틱 Diff, `TemporalFilmstrip`(`3×4` 시트 PNG + 2D `EntityId` BBox JSON), `ImpactSync`/`LocomotionFeel`(`foot_skate`), `PersonaPlaytestBot` & `FunProxyReport`(Action Entropy, Tension Wave, 불합리함 검출).
- **에셋 레이어 오버레이 (`ADR-012`):** `asset_layer.json` 기반 무복사 `[game, engine]` 오버레이 마운트, `allowed_overrides` 허용 목록 검증, 배포 시점 `PakBuilder::build_from_vfs` 병합, `blender_addon_v2/asset_layer.py` 소유 레이어 내부 익스포트 격리.
- **폐루프 프로시저럴 오디오 (`ADR-013`):** `supercollider-mcp`(Stage 0 오디션) → SuperCollider NRT(`SC_OUT_WAV`/`SC_PARAMS_JSON`) → Python 음향 감사(`dsp_core.py`) → `.scd` 근본 수정 → 레벨 보존형 `polish_audio` → Rust `cook-audio`(믹싱/LUFS/OGG/`.bank`) → 사후 코덱 감사(`audit_audio.py`).

## 문서

- [아키텍처 설계서 (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md) — 이중 닫힌 루프, 6대 핵심 불변식, **ADR-001~013**, 엔진 9-크레이트(+ `game_next`) 토폴로지, 리소스 제작 3원화 & 웹 `Data Atlas`, 런타임 플러그인/스트리밍 LOD/진화형 NPC AI/AI 자가 검증/에셋 레이어 오버레이/폐루프 오디오 규약
- [상세 구현 계획서 (`docs/IMPLEMENTATION_PLAN.md`)](docs/IMPLEMENTATION_PLAN.md) — Core MVP 5대 축, Phase 0-A ~ Phase 6 작업 항목(조기 Auto-Cook 핫리로드 & `Data Atlas` 반영), 자동화 완료 검증 게이트

## 현재 워크스페이스 구조 (Phase 6 완료 — 전체 로드맵 완수)

```text
ubuntunux-engine/
├── Cargo.toml
├── clippy.toml
├── rustfmt.toml
├── docs/
│   ├── ARCHITECTURE.md
│   └── IMPLEMENTATION_PLAN.md
├── asset_layer.json            # ADR-012: 엔진 기본 에셋 레이어 매니페스트 (`ubuntunux-engine`)
├── assets/                     # ADR-012: 엔진 기본 런타임 에셋 (`assets/<domain>/engine/...`, 9개 파일)
├── assets_src/                 # ADR-012: 엔진 레이어 `.blend` 소스 규칙 안내
├── tools/
│   ├── audio/                         # ADR-013: 폐루프 프로시저럴 오디오 도구 (dsp_core, sc_pipeline, audit_audio, _template_nrt.scd, tests/)
│   ├── build_engine_assets_blender.py # ADR-012: `LayerExportContext` 기반 엔진 기본 에셋 빌더
│   ├── cleanup_tmp_runs.py # StoneAge 방식 로컬 tmp/<YYYYMMDD_HHMMSS>_<tag>/ 자동 정리기 (7일 / 20개 / 500 MB, 최소 1개 유지)
│   ├── verify_engine.py    # 엔진 단독 검증 러너 (`run_test.sh` 진입점)
│   └── visualize_data.py   # Phase 1-C/2: 서버리스 정적 HTML / 로컬 서버 4-뷰 웹 Data Atlas (+ sim-balance / FunProxyReport 차트)
├── run_test.sh             # 로컬 tmp/ 보관 + 자동 정리 통합 검증 진입점
├── blender_addon_v2/     # Phase 4+: Blender 5.3.1 5종 익스포터 + asset_layer.py(레이어 격리 v2.1.0) + ingest_raw(.blend 저장) + 순수 Python 4방향 프리뷰 + Live-Link
├── spec/                 # 언어 중립 계약 번들 (ASSET_FORMAT_SPEC.md, schemas/*.schema.json 27종, golden_fixtures/ 33KB, verify_cross_lang.py)
├── studio_web/           # Phase 6: WebSocket 양방향 실시간 튜닝 슬라이더·커브·A/B 프리셋 보드 + 리포트 통합 UI
├── shaders/
│   ├── slang/            # common/camera.slang, passes/{static_pbr,skinned_pbr,landscape_cdlod,sprite_2d}.slang
│   └── glsl/             # postfx/{tonemap_luma,lookdev_postfx}.comp, culling/hiz_cull.comp, volumetrics/froxel_fog.comp, ocean/fft_ocean.comp
└── crates/
    ├── core_ids/         # Layer 0: Handle<T>, HandleAllocator, HandleArena, AssetGuid
    ├── core_math/        # Layer 0: LH Y-Up, intrinsic Y-Z-X Euler, Reversed-Z, Ortho, Halton(2,3), Aabb/Obb, SeededRng
    ├── core_schema/      # Layer 0: 프로토콜, FramePacket(+Sprite2d/TileChunk/LookDev/Halton), VirtualAssetIo, AssetManifest, Cooking/Filmstrip/HotReload, TuningStore(generation)
    ├── sim_world/        # Layer 1: Hybrid SimWorld, 8페이즈 SimPlugin/SimSchedule, BehaviorRegistry, TypedResources, RelationTable, CosmeticWorld, rayon parallel_gather_apply, FlightRecorder, ReplayBundle Diff
    ├── sim_kits/         # Layer 1: spatial(.hfield/BVH/Chunk), physics(rapier3d 0.36), navigation(A*/FlowField/Boids), motor(6-DoF/SpringArm), agent_ai(6종), scenario_coop, playtest_eval(4종 봇/ImpactSync/LocomotionFeel), ui_core(SlotMap 2-Pass/ClipMask/9-Slice/포커스)
    ├── engine_render/    # Layer 2: Vulkan 1.3 DynamicRendering/Sync2/Dedicated Transfer Queue 프로브, L1VramPool(gpu-allocator), RenderGraph(11 Feature), Zero-Pop LOD/STBN/CDLOD, 65-bone Skinning/MasterPose/Sockets, 2D SpriteBatch, font(swash 한글 TTF), LookDev Compute PostFX, SSIM, 3×4 Filmstrip/AOV
    ├── engine_runtime/   # Layer 2: VFS(LocalFs, UBPK Pak, L3 CAS, TLS 1.3 CDN, 4-Lane), AutoCookWatcher, HotReloadBridge, LiveLinkServer, StudioServer(RFC 6455 WS), platform(2-Frame Ring/TransferQueueCoordinator), audio(vorbis_rs 3D 공간 오디오), net(UDP 루프백/롤백/보안 업로드), watchdog, runner
    ├── engine_pipeline/  # Layer 3: asset_db, cook_3d(.hfield/LOD0..3/HLOD/Impostor), cook_tex(PBR/ORM/BC7 Mip-Tail), cook_audio(Foley+.scd NRT/LUFS/OGG), cook_shd(13모듈 스위트 + .spv/.reflect.json 디스크 출력)
    ├── forge_cli/        # Layer 3 (0% 런타임 의존성): 전 언어(Rust/Haskell/Zig) 공용 쿠커/MCP(8도구)/골든 픽스처 검증기
    ├── engine_cli/       # Layer 3: dump-schemas, headless-sim, inspect-fixtures, asset-db, asset-layers, cook-tex, cook-audio, cook-shd, mcp-asset(8도구), atlas, capture-filmstrip, check-shaders, offscreen-shot, sim-balance, npc-soak, replay-debug, phase3-bench, ingest-raw, livelink-test, phase5-verify, studio
    └── game_next/        # Layer 3: "Hearth & Ruin Frontier" 차기작 범용성 버티컬 슬라이스 (domain/balance/app/verify-e2e)
```

## 빠른 시작

```bash
# 엔진 통합 검증 러너 (결과를 로컬 tmp/<YYYYMMDD_HHMMSS>_<tag>/에 저장하고 자동 정리)
./run_test.sh --profile full --build --static
./run_test.sh --profile quick
./run_test.sh --cleanup --dry-run
./run_test.sh --self-test

# 포맷 · 린트 · 전체 테스트
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 에셋 레이어 오버레이 검증 및 Blender 레이어 단위 테스트 (`ADR-012`)
cargo run --release -p engine_cli -- asset-layers --project-root . --strict \
  --resolve assets/meshes/engine/unit_cube.gltf
python3 -m unittest discover -s blender_addon_v2/tests -t .

# 폐루프 프로시저럴 오디오 파이프라인 · 감사 · 단위 테스트 (`ADR-013`)
python3 -m unittest discover -s tools/audio/tests -t tools/audio
python3 tools/audio/sc_pipeline.py --self-test
python3 tools/audio/audit_audio.py --project-root .

# 코드 기반 JSON Schema 덤프
cargo run -p engine_cli -- dump-schemas

# 결정론적 헤드리스 시뮬레이션 (50 액터 × 10,000 틱 + 쌍둥이/롤백/드라이런 검증)
cargo run --release -p engine_cli -- headless-sim --actors 50 --ticks 10000 --verify-determinism

# StoneAge 리소스 픽스처 읽기 전용 스캔
cargo run -p engine_cli -- inspect-fixtures --resources-dir /mnt/Workspace/StoneAge/resources

# Asset DB 병렬 BLAKE3 스캔 · Ed25519 서명 · 다단계 역참조 영향 분석
cargo run --release -p engine_cli -- asset-db scan \
  --root /mnt/Workspace/StoneAge/resources \
  --out-manifest /tmp/stoneage_manifest.json
cargo run --release -p engine_cli -- asset-db impact \
  --manifest /tmp/stoneage_manifest.json \
  --targets textures/props/power_stone_base.dds

# 결정론적 NPC 50명 × 100,000틱 병렬/순차 BLAKE3 일치 소크 테스트 (~2.05s, 48,772 ticks/sec)
cargo run --release -p engine_cli -- npc-soak --npcs 50 --ticks 100000 --seed 20261227 --verify-determinism

# 병렬 몬테카를로 밸런스(1,000회, ~1.4ms) & 시간 여행 1틱 Diff 디버거
cargo run --release -p engine_cli -- sim-balance --runs 1000 --out-json /tmp/engine_balance.json
cargo run --release -p engine_cli -- replay-debug --out-json /tmp/engine_replay.json

# Phase 3 멀티패스 RenderGraph · Look-Dev Compute PostFX · LOD/HLOD/Impostor · SSIM 벤치마크 (VVL 0/0)
cargo run --release -p engine_cli -- phase3-bench --out-dir /tmp/engine_p3

# Phase 5 한글 TTF 폰트 아틀라스 · 3D 공간 오디오 · 2-Frame Ring/워치독 · 4-Lane 스트레스 · UDP 롤백 검증 (VVL 0/0)
cargo run --release -p engine_cli -- phase5-verify --assets-root .. --out-dir /tmp/engine_p5

# Phase 6 studio_web 실시간 WebSocket 튜닝 스튜디오 & game_next 전체 E2E 검증 (VVL 0/0, SSIM 1.0000)
cargo run --release -p engine_cli -- studio --project-root .. --out-html /tmp/studio_web.html --self-test
cargo run --release -p game_next -- verify-e2e --out-dir /tmp/game_next_e2e

# 언어 중립(Rust/Haskell/Zig 공용) forge_cli · .spv/.reflect.json · 골든 픽스처 교차 검증
cargo run --release -p forge_cli -- verify-golden --spec-dir spec
python3 spec/verify_cross_lang.py --spec-dir spec
cargo run --release -p forge_cli -- cook-shd --suite-dir shaders --out-dir /tmp/cooked_shaders

# 듀얼 셰이더(Slang + GLSL) 컴파일 및 spirq 리플렉션 검증
cargo run --release -p engine_cli -- check-shaders

# 헤드리스 Vulkan 1.3 오프스크린 렌더링 (PNG + 2D BBox + GPU 타임스탬프 JSON, VVL 0 에러/경고)
cargo run --release -p engine_cli -- offscreen-shot \
  --mesh meshes/props/power_stone.gltf \
  --texture textures/props/power_stone_base.dds \
  --out-png /tmp/engine_offscreen.png \
  --out-telemetry /tmp/engine_telemetry.json \
  --out-bboxes /tmp/engine_bboxes.json
```

## 라이선스

BSD 2-Clause License — [LICENSE](LICENSE)
