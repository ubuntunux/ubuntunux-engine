# ubuntunux-engine

차기작에 즉시 투입 가능한 **AI-Native Rust 3D 게임 엔진 & MCP 리소스 제작 파이프라인** 워크스페이스입니다.

`RustEngine3D`(~6.7만 줄)와 `StoneAge`(~17.5만 줄)에 축적된 핵심 자산을 선별 이식하되, `static mut` 전역 포인터·라이프타임(`'a`) 전염·GPU-로직 결합을 제거하고 **엔진 9-크레이트(+ `game_next`) 도메인 통합 + 리소스 제작 3원화 + 웹 브라우저 `Data Atlas` + Zero-Step 자동 핫리로드 + MCP 닫힌 루프**로 재설계했습니다.

> **업스트림 동기화 원칙:** `RustEngine3D`와 `StoneAge`는 계속 변경되므로, 기능을 옮겨올 때마다 [AGENTS.md](AGENTS.md)의 **Pre-Port Upstream Re-Audit 게이트**에 따라 최신 커밋을 재분석하고 설계/구현 계획 문서를 먼저 갱신합니다. (기준선 `2026-12-28`: `RustEngine3D @ 33629d9`, `StoneAge @ d2b7a9ab`)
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
- **현대적 `Hybrid G-Buffer Deferred` · GPU-Driven Indirect · Bindless (`ADR-008` v2.5):** Vulkan 1.3 `DynamicRendering` 4-MRT G-Buffer + `Hi-Z` Indirect Draw + 전역 `Set 0` Bindless/`MaterialData` SSBO + Slang 서피스 아키타입(`Triplanar`/`CDLOD`/`Foliage`/`Face`/`StylizedFX`/`DynamicStamp`) + `Deferred Decal` + `GTAO/SSR/SSGI`/동적 IBL + Compute `Bruneton Sky`/`Froxel Fog`/`FFT Ocean`·통합 `Water`/`Waterfall` + 이중 해상도 `TAAU+RCAS`(`RenderUpscaler`) + `Bokeh DoF`/`Motion Blur`/`CoD Tent Bloom`/`God-Rays`/`AgX`·`ACES`+`32³` LUT/`16-Bit Retro` + `Forward Translucent` + `Camera-Relative Rendering`으로 `StoneAge` 100% 패리티 이상과 `RPG/FPS/RTS/2D/Flight` 다장르를 모두 수용합니다.
- **Universal SPIR-V Pipeline (`ADR-002`):** 신규/월드 서피스 셰이더는 **Slang(`slangc`)**, 패스 독립형 Compute/LUT/PostFX `StoneAge` `.glsl` 셰이더는 **`glslangValidator`**로 병행 컴파일해 동일한 `spirq` 리플렉션 검증을 통과시킵니다.
- **Pure-Rust Hybrid Audio (`ADR-003`):** `kira`/`cpal` 3D 믹서 + 실음원 Foley 레이어 & SuperCollider `.scd` NRT 합성 레이어.
- **확장성 & 런타임 핫스왑 (`ADR-009`):** 고정 8페이즈 `SimPlugin`/`SimSchedule`, `BehaviorRegistry` 전략 교체, 선언형 `RenderFeature` 노드, 세대 캐시형 `TuningParam<T>`로 `dlopen` 없이도 안전하게 런타임 변경을 지원합니다.
- **스트리밍 캐시 · 4-Lane 로딩 · 무튀김 LOD (`ADR-010`):** `L3 Disk CAS` ↔ `L2 Epoch 취소/예측 큐` ↔ `L1 gpu-allocator VRAM + Mip-Tail-First DDS`, 4-Lane 비동기 로딩(바닥 안전 락), `SSE ±10%` + `STBN` 디더 크로스페이드 + `CDLOD` + `HLOD`/Octahedral Impostor.
- **진화형 NPC AI (`StoneAge` 범용 코어, 라이프심 로직 제외):** `AgentDna`, `NeuralMemoryGraph`(8대 `AffectDrive` + `LTP`), `SelfMonitor`(원심 복사 피드백), `VolitionEvaluator`(자발적 거절/설명), 5중 융합 유틸리티 + `PlayPattern`, `NpcMind` + `StoryletDirector` + 무대사 `Somatic` 계층. (`wardrobe` 잔재는 Phase 9-A에서 제거 완료)
- **AI 자가 플레이 · 감각/재미 · 시간 여행 디버깅 (`ADR-011`):** Black-Box `FlightRecorder` + `replay-debug` 1틱 Diff, `TemporalFilmstrip`(`3×4` 시트 PNG + 2D `EntityId` BBox JSON), `ImpactSync`/`LocomotionFeel`(`foot_skate`), `PersonaPlaytestBot` & `FunProxyReport`(Action Entropy, Tension Wave, 불합리함 검출).
- **에셋 레이어 오버레이 (`ADR-012`):** `asset_layer.json` 기반 무복사 `[game, engine]` 오버레이 마운트, `allowed_overrides` 허용 목록 검증, 배포 시점 `PakBuilder::build_from_vfs` 병합, `blender_addon_v2/asset_layer.py` 소유 레이어 내부 익스포트 격리.
- **폐루프 프로시저럴 오디오 (`ADR-013`):** `supercollider-mcp`(Stage 0 오디션) → SuperCollider NRT(`SC_OUT_WAV`/`SC_PARAMS_JSON`) → Python 음향 감사(`dsp_core.py`) → `.scd` 근본 수정 → 레벨 보존형 `polish_audio` → Rust `cook-audio`(믹싱/LUFS/OGG/`.bank`) → 사후 코덱 감사(`audit_audio.py`).
- **범용 프레임워크 분리 & 프로덕션 런타임 파이프라인 (`ADR-014`):** 특정 게임 전용 로직(라이프심/고유 전투 공식)의 엔진 유입을 차단하고, Layer 1 고정 틱 결정론 스켈레탈 애니메이션(`sim_kits::anim`), 분리형 공유/리타게팅 `.gltf` 애니메이션 클립(+단일 파일 겸용) 및 Blender 계층 익스포트, `.scene`/`.model`/`.matinst`/`.fx`/`.scenario` 런타임 로더를 구축합니다.

## 문서

- [아키텍처 설계서 (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md) — 이중 닫힌 루프, 6대 핵심 불변식, **ADR-001~014**, 엔진 9-크레이트(+ `game_next`) 토폴로지, `Hybrid G-Buffer Deferred + Indirect + Bindless` 렌더링 표준, 범용 프레임워크 분리 규약(`ADR-014`)
- [상세 구현 계획서 (`docs/IMPLEMENTATION_PLAN.md`)](docs/IMPLEMENTATION_PLAN.md) — Core MVP 5대 축, Phase 0~6 기반 감사표, **Phase 7~10 프로덕션 런타임 · 범용 프레임워크 세부 구현 계획 (게임 제작 돌입 게이트)**

## 현재 워크스페이스 구조 (Phase 0~10 전 단계 완료 — 게임 제작 돌입 게이트 통과 ✅)

```text
ubuntunux-engine/
├── Cargo.toml
├── clippy.toml
├── rustfmt.toml
├── docs/
│   ├── ARCHITECTURE.md
│   └── IMPLEMENTATION_PLAN.md
├── asset_layer.json            # ADR-012: 엔진 기본 에셋 레이어 매니페스트 (`ubuntunux-engine`, `shaders -> ubuntunux_asset_manager/shaders`)
├── assets/                     # ADR-012: 엔진 기본 런타임 에셋 (`assets/<domain>/engine/...`, 9개 파일)
├── assets_src/                 # ADR-012: 엔진 레이어 `.blend` 소스 규칙 안내
├── ubuntunux_asset_manager/    # 공용 서브모듈 (0% 런타임 의존성: core_ids/math/schema, engine_pipeline, forge_cli, spec, shaders, blender_addon_v2, studio_web, tools/audio, visualize_data.py, cleanup_tmp_runs.py)
├── tools/
│   ├── build_engine_assets_blender.py # ADR-012: `LayerExportContext` 기반 엔진 기본 에셋 빌더
│   └── verify_engine.py        # 엔진 단독 검증 러너 (`run_test.sh` 진입점)
├── run_test.sh                 # 로컬 tmp/ 보관 + 자동 정리 통합 검증 진입점
└── crates/                     # 엔진 전용 6-크레이트 (`core_*`, `engine_pipeline`, `forge_cli`는 서브모듈에서 path 참조)
    ├── sim_world/              # Layer 1: Hybrid SimWorld, 8페이즈 SimPlugin/SimSchedule, BehaviorRegistry, TypedResources, RelationTable, `.fx` CosmeticWorld(파티클/리본 트레일), rayon parallel_gather_apply, FlightRecorder, ReplayBundle Diff
    ├── sim_kits/               # Layer 1: anim(샘플러/블렌드/마스크/루트모션/리타게팅/2-Bone IK/Notify/소켓), action_timeline/input_buffer/stat_modifier, camera_rig(락온/셰이크), nav_agent(코너스무딩/회피/끼임복구), tactical_ai(AiProfile 곡선), spawn_director, spatial(.hfield/Chunk), spatial_bvh(8-bin SAH), motor(6-DoF/SpringArm), motor_kinematic(경사/계단/벽슬라이드/분리), hit_query(3D 캡슐 스윕), physics(rapier3d 0.36/복합 셰이프/관절 제한 래그돌), navigation(A*/FlowField/Boids), agent_ai(6종), scenario_coop(`.scenario` v2 `ScenarioPlayer`/Catmull-Rom/하드컷/`ControlMode` 인계), playtest_eval(4종 봇/ImpactSync/LocomotionFeel), ui_core(SlotMap 2-Pass/ClipMask/9-Slice/포커스/호버·클릭), l10n(EN/KR 폴백/CJK 줄바꿈)
    ├── engine_render/          # Layer 2: Vulkan 1.3 실행형 RenderGraph(이중 해상도/L1VramPool 실앨리어싱), 통합 실시간 풀 그래픽스 파이프라인(`FullGraphicsRuntime` `StoneAge Ultra` 패리티: 6종 G-Buffer 아키타입, 2-Pass `Hi-Z` 오클루전 컬링, 4-Cascade PCSS `CSM`+8-Light `DPSM`+접촉 그림자, `16×9×24` 3D Clustered 라이팅, 5-Mip Split-Sum GGX IBL+`256×256` BRDF LUT, `N=256` 2D Stockham IFFT 바다+`water_surface_ultra`, Multi-Scatter 대기+3D 구름+`160×90×64` Froxel 안개, 시간축 SSR/SSGI, 8종 LUT 프리셋, 15종 라이브 `1.0x` AOV 뷰, `present_srgb` 무-이중감마 스왑체인 블릿), `ultra_showcase`(무로직 절차적 쇼케이스), Dedicated Transfer Queue, Live AOV Inspector, GeometryArena + Bindless + Deferred Decals, GPU Compute 파티클·리본 트레일(`ParticlesFxPass`), TAAU+RCAS(`RenderUpscaler`)·MotionBlur·BokehDoF·Bloom·GodRays·AutoExposure·AgX/ACES+LUT32·Outline·16-Bit Retro, 네이티브 `1.0x` GPU 오버레이(UI/`swash`/Sprite2D/`DebugWire`), glTF 스킨/공유·내장 애니 디코더(`assets_skinned.rs`), Zero-Pop LOD/STBN/CDLOD, 65-bone Skinning/Sockets, 2D SpriteBatch, swash 한글 TTF, SSIM, 3×4 Filmstrip
    ├── engine_runtime/         # Layer 2: VFS(LocalFs, UBPK Pak, L3 CAS, TLS 1.3 CDN, 4-Lane), `SceneRuntimeLoader`(.scene/.hfield/.model/.matinst), AutoCookWatcher, HotReloadBridge, LiveLinkServer, StudioServer(RFC 6455 WS), platform(2-Frame Ring/TransferQueueCoordinator), audio(vorbis_rs 3D 공간 오디오 + `cpal` 출력 스트림/보이스 스틸링/BGM 크로스페이드/SimAudioRouter), input_devices(`gilrs` 게임패드/Raw 마우스 델타/리바인딩), persistence(버전 관대형 원자적 Save/Options + BLAKE3), console_overlay(`EngineCommand`/`EngineQuery` 콘솔), net(UDP 루프백/롤백/보안 업로드), watchdog, runner(`DeterministicLockstep` / `PipelinedTwoFrameRing`, `InputEvent::TextInput`, `RuntimeApp::on_pre_render` 훅)
    ├── engine_cli/             # Layer 3: dump-schemas, headless-sim, inspect-fixtures, asset-db, asset-layers, cook-tex, cook-audio, cook-shd, mcp-asset(8도구), atlas, capture-filmstrip, check-shaders, offscreen-shot, sim-balance, npc-soak, replay-debug, phase3-bench, ingest-raw, livelink-test, phase5-verify, phase7a-verify, phase7b-verify, phase7c-verify, phase7d-verify, phase7e-verify, phase7f-verify, phase8a-verify, phase8b-verify, phase8c-verify, phase9a-verify, phase9b-verify, phase9c-verify, studio
    └── game_next/              # Layer 3: "Hearth & Ruin Frontier" 차기작 범용성 버티컬 슬라이스 (domain/balance/app/verify-e2e)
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

# 에셋 레이어 오버레이 검증 및 Blender 레이어 단위 테스트 (`ADR-012`, `ubuntunux_asset_manager` 서브모듈)
cargo run --release -p engine_cli -- asset-layers --project-root . --strict \
  --resolve assets/meshes/engine/unit_cube.gltf
(cd ubuntunux_asset_manager && python3 -m unittest discover -s blender_addon_v2/tests -t .)

# 폐루프 프로시저럴 오디오 파이프라인 · 감사 · 단위 테스트 (`ADR-013`)
(cd ubuntunux_asset_manager && python3 -m unittest discover -s tools/audio/tests -t tools/audio)
python3 ubuntunux_asset_manager/tools/audio/sc_pipeline.py --self-test
python3 ubuntunux_asset_manager/tools/audio/audit_audio.py --project-root .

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
cargo run --release --manifest-path ubuntunux_asset_manager/Cargo.toml -p forge_cli -- verify-golden --spec-dir ubuntunux_asset_manager/spec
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
