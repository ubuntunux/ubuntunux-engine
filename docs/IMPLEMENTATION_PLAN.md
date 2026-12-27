# ubuntunux-engine 상세 구현 계획서 (v2.3)

본 문서는 [ARCHITECTURE.md](ARCHITECTURE.md)의 **엔진 9-크레이트(+ `game_next`) · 리소스 제작 3원화 · 웹 `Data Atlas` · 런타임 플러그인/핫스왑(`ADR-009`) · 3계층 스트리밍 캐시/4-Lane 로딩/무튀김 LOD(`ADR-010`) · `StoneAge` 진화형 NPC AI 6대 서브시스템 · AI 자가 플레이/감각·재미 텔레메트리/시간 여행 디버깅(`ADR-011`)**을 **Tracer Bullet + Always-Green** 전략으로 구현하기 위한 단계별 실행 계획과 완료 검증 게이트를 정의합니다.

---

## 1. 구현 전략 및 협업 방식

- **항상 초록불(Always-Green):** 매 커밋/단계마다 `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`가 통과해야 합니다.
- **얇은 수직 관통 + 빠른 이터레이션 우선:** 오프라인 수동 쿠킹을 줄이고, **Zero-Step Auto-Cook Watcher + 라이브 핫리로드(`engine_runtime`) + 웹 브라우저 `Data Atlas`**를 Phase 1부터 앞당겨 개통합니다.
- **리소스 제작 3원화 (`ADR-006`):**
  - 3D·공간·타임라인(`mesh`, `model`, `effect(fx)`, `game_scene`, `scenario`) → **Blender 5.3 (`blender_addon_v2` + Live-Link)**
  - 비공간 데이터·메타데이터(`game_data`, `.matinst`, `.bank`, `l10n`, 태그) → **스키마 텍스트(JSON/TOML, `data.blend` 폐지) + 웹 브라우저 `Data Atlas`**
  - UI → **`sim_kits::ui_core` 선언형 `SlotMap` 2-Pass + Python 프로시저럴 텍스처 스크립트**
- **AI 주도 구현 + 마일스톤 브리핑 (`ADR-005`):** AI가 구현·검증을 주도하고 단계 완료 시 핵심 계약·검증 결과를 브리핑합니다.
- **작업 완료 4단계 게이트:** 모든 작업 종료 전 [`AGENTS.md`](../AGENTS.md)의 4단계 게이트(① 의도 대조 & `fmt`/`clippy`/`test`, ② 실행/플레이 테스트, ③ 변경 내역 점검 및 커밋 메시지 초안 제시 — 에이전트 직접 `git commit`/`git push` 금지, ④ 마일스톤 브리핑)를 통과합니다.
- **게임 주도 실전 검증 + 엔진 로드맵 준수 & 문서 동시 갱신:** 동반 게임(`GoldenHammer`: 전략 지역 수복 캠페인 + 결정론적 3D 액션 전투 이중 루프) 개발을 중심으로 필요한 엔진 기능을 실전 검증하되, **전체적인 개발 진행 순서는 본 문서의 Phase 로드맵(Phase 0-A ~ Phase 6: `Data Atlas` DAG, `OffMapSimState`/`sim-balance` 경로·생존 시뮬레이션, 동적 무기 소켓, 캠페인 지도 UI 등)을 따릅니다.** 각 작업/Phase 완료 시 엔진 문서(`README.md`, `docs/ARCHITECTURE.md`, `docs/IMPLEMENTATION_PLAN.md`)와 게임 쪽 문서를 항상 함께 업데이트합니다.
- **업스트림 재분석 우선 원칙 (Pre-Port Upstream Re-Audit):** `RustEngine3D` 및 `StoneAge`에서 기능/모듈을 옮겨올 때마다 최신 업스트림 커밋과 대상 파일을 읽기 전용으로 재분석하고 [`ARCHITECTURE.md`](ARCHITECTURE.md) 및 본 문서를 먼저 갱신합니다. (`2026-12-27` 기준선: `RustEngine3D @ aa6dab0`, `StoneAge @ 3b7015cf`)

### Core MVP 5대 축 (최소 실행 가능 엔진 기준)
1. 무전역 커널 (`core_ids`, `core_math`, `core_schema`, `sim_world`) — **Phase 0-A (완료)**
2. SPIR-V(Slang + GLSL) 헤드리스 Vulkan 1.3 오프스크린 렌더러 (`engine_pipeline::cook_shd`, `engine_render` 최소판) — **Phase 0-B (완료)**
3. 에셋 DB·쿠커·웹 `Data Atlas` + **조기 Auto-Cook Watcher & 라이브 핫리로드** (`engine_pipeline`, `tools/visualize_data.py`, `engine_runtime` 최소판) — **Phase 1**
4. 순수 CPU 게임플레이 키트 (`sim_kits`: `spatial`, `navigation`, `motor`, 필요 시 `physics`(`rapier3d`)) — **Phase 2**
5. Blender 통합 애드온(`mesh`/`model`/`fx`/`scene`/`scenario` + Live-Link) & 3D 오디오/UI/워치독 완성 — **Phase 4 ~ 5**

---

## 2. 전체 로드맵 개요

```mermaid
flowchart LR
    P0A["Phase 0-A: Pure Kernel & CLI (완료)"] --> P0B["Phase 0-B: SPIR-V(Slang+GLSL) & Vulkan Offscreen (완료)"]
    P0B --> P1["Phase 1: engine_pipeline, Data Atlas & Auto-Cook Hot-Reload"]
    P1 --> P2["Phase 2: Pure CPU sim_kits & sim-balance"]
    P1 --> P3["Phase 3: RenderGraph, Early Look-Dev & Features"]
    P2 --> P4["Phase 4: blender_addon_v2 (5종 통합) & Live-Link"]
    P3 --> P4
    P4 --> P5["Phase 5: UI Core, Pure-Rust 3D Audio & Watchdogs"]
    P5 --> P6["Phase 6: studio_web Live Sliders & game_next"]
```

---

## 3. 단계별 상세 구현 및 완료 검증 게이트

### Phase 0-A: Pure Kernel, Deterministic `SimWorld` & CLI Spine *(완료)*

- **대상 크레이트:** `core_ids`, `core_math`, `core_schema`, `sim_world`, `engine_cli` (`dump-schemas`, `headless-sim`, `inspect-fixtures`)
- **완료 검증 결과:** `fmt`/`clippy` 0 경고, `20/20` 테스트 통과, `50 액터 × 10,000 틱` `53.83 ms` (`185,764 ticks/sec`), `StoneAge/resources` 읽기 전용 `10,298`개 파일 스캔, 모든 `.rs` 파일 `≤ 600 LOC`.

---

### Phase 0-B: SPIR-V 듀얼 프론트엔드(Slang + GLSL) & 헤드리스 Vulkan 1.3 오프스크린 관통 *(완료)*

- **목표:** 스왑체인/창 없이 `StoneAge`의 실제 정적 `.gltf` 메쉬 1개와 `.dds` 텍스처 1장을 SPIR-V 리플렉션 파이프라인 + Vulkan 1.3(`DynamicRendering` + `Synchronization2`)으로 오프스크린 렌더링하여 PNG와 GPU 타임스탬프 JSON을 뽑습니다.
- **작업 목록:**
  1. **Slang 툴체인 세팅 (`ADR-002`):** 공식 `slangc` 릴리스 바이너리 고정 설치 및 `SLANGC` / `glslangValidator` 버전 체크.
  2. **`crates/engine_pipeline` (최소 `cook_shd`):** 신규/서피스 `*.slang`(`slangc`)과 패스 독립형 Compute/LUT/PostFX `*.glsl`(`glslangValidator`) **양쪽 모두** SPIR-V로 컴파일하고 `spirq` 리플렉션으로 PushConstant(`≤ 128B`), `mat3` 16B 정렬, 디스크립터 바인딩 테이블을 자동 검증.
  3. **`shaders/` (초기):** `slang/common/camera.slang`, `slang/passes/static_pbr.slang` (+ Compute/PostFX GLSL 호환 샘플 1종 검증) — **CPU(`extract_render_packet`)에서 `f64`/청크 차이로 계산된 `camera_relative_matrix`를 받는 `Camera-Relative Rendering` 첫 셰이더부터 적용**.
  4. **`crates/engine_render` (최소 `rhi`, `rhi_vk`):** Swapchain 없는 헤드리스 Vulkan 1.3 인스턴스/디바이스(RTX 4080 SUPER 등 Discrete GPU 우선 + VVL 활성), `DynamicRendering` + `Synchronization2` 단일 컬러/뎁스 오프스크린 타겟, `GpuProfiler` 타임스탬프, PNG readback. **의존성 역전으로 하위 경계에 `VirtualAssetIo` 트레이트를 정의하고 CLI가 `LocalFsProvider`를 주입 (직접 `std::fs` 호출 금지).**
  5. **`engine_cli offscreen-shot`:** `SimWorld` → `RenderFramePacket` → `engine_render` 연결, **2D 스크린 바운딩 박스 ↔ `EntityId` 역매핑 JSON**, PNG + `telemetry.json` 출력 및 **`sim_world` 초기 `FlightRecorder` 이벤트 링버퍼 훅** 연결.
- **완료 검증 결과 (Exit Gate 통과):**
  - `slangc v2026.24.2` + `glslangValidator 14.3.0` + `spirq 1.3.0` 듀얼 프론트엔드 검증 통과 (`static_pbr.slang` VS/FS push constant `96B`, `tonemap_luma.comp` GLSL push constant `16B`, `> 128B` 거부 네거티브 테스트 통과)
  - `engine_cli offscreen-shot`이 `StoneAge` 실제 `power_stone.gltf`(456 verts, 152 tris) + `power_stone_base.dds`(1024×1024 BC1 sRGB, 11 mips)을 RTX 4080 SUPER에서 `220.2 ms`(GPU `0.156 ms`) 내 정상 PNG + 2D `EntityId` BBox JSON(`visible: true`) + `telemetry.json`으로 출력, PNG 시각 확인 완료
  - Vulkan 1.3 Validation Layer 에러 **0건**, 경고 **0건** (`DynamicRendering` + `Synchronization2`, `VirtualAssetIo` 경계, `FlightRecorder` 링버퍼, `engine_runtime` 실행 루프/그레이스풀 종료 포함)

---

### Phase 1: MCP 리소스 팩토리 · 웹 `Data Atlas` · 조기 Auto-Cook 핫리로드

- **목표:** 대량 이식 전에 에셋 DB/쿠커/MCP 서버, **사람이 브라우저로 확인하는 `Data Atlas`**, 그리고 **파일 저장 즉시 반영되는 Auto-Cook Watcher + 최소 `winit` 프리뷰 핫리로드**를 먼저 개통합니다.
- **작업 목록:**
  1. **`engine_pipeline::asset_db`:** `BLAKE3` 기반 `asset_manifest.json`(+ **`ed25519` 서명 포맷 및 Content-Addressed 캐시 규격**), 태그 카탈로그(실측 치수·삼각형·본·콜리전·VRAM 자동 기록), 다단계 역참조 DAG, `--impact` 드라이런 및 롤백.
  2. **`engine_runtime::vfs` (`VirtualAssetIo` 구현체):** `LocalFsProvider` / `PakChunkProvider` / **`HttpCdnStreamCache`(`rustls` TLS 1.3 + `ed25519` + `BLAKE3` 검증 + Data-Only 크기 한도)**, **`L3` `LZ4`/`Zstd` 원자적(`temp→rename`) 디스크 캐시 + LRU/LFU 상한**, **`L2` Epoch 취소·속도 예측 원뿔 우선순위 큐**, **4-Lane 락-프리 로딩 파이프라인**, 내장 Placeholder 스왑.
  3. **`engine_pipeline::cook_tex`:** PBR 알베도/노멀 물리 범위 감사기 + `ORM` 채널 패커(`*.pack.json`) + **`Mip-Tail-First` `BC7`/`BC5`/`BC4`/`RGBA8` DDS 쿠킹(`≤ 64×64` 기본 내장 테일)** + VRAM 전/후 리포트.
  4. **`engine_pipeline::cook_audio`:** WAV/OGG 디코더 + **하이브리드 레이어 `.bank` 스키마(`Transient Foley` + `SuperCollider .scd` NRT `sclang` 합성 레이어)** + 음향 텔레메트리(`integrated_lufs`, `true_peak_dbtp`, `crest_factor_db`, `dc_offset`, 3대역 에너지 비율, 루프 Zero-Crossing 클릭 오차) + 목표 라우드니스/스펙트럼 정규화 & Ogg/Opus 쿠킹.
  5. **`engine_cli mcp-asset`:** stdio MCP 프로토콜로 `asset.search`, `asset.impact_dry_run`, `asset.rollback`, `texture.inspect_and_cook`, `audio.analyze_and_cook`, `shader.verify` 노출.
  6. **웹 브라우저 `Data Atlas` (`tools/visualize_data.py` + `engine_cli atlas`):** 서버리스 정적 HTML 및 로컬 웹 서버 양쪽을 지원하며 ① 에셋 갤러리·역참조 DAG, ② `game_data` 아키타입 상속 트리·테이블·레시피/테크/스토리렛 그래프·AI 커브/시냅스/`AffectDrive`/`Volition` 인스펙터·2D 스프라이트/타일 프리뷰, ③ 오디오 `<audio>` 청음기·파형/루프 경계·스펙트럼/LUFS 게이지, ④ EN/KR 로컬라이제이션·`Diagnostic` 보드 및 **`FlightRecorder` / `Game-Feel` / `Tension Wave` / `TemporalFilmstrip` 뷰어** 제공.
  7. **조기 개발 루프 & 시간축 시각 캡처 (`engine_runtime` 최소판 + `engine_cli capture-filmstrip`):** 최소 `winit` 프리뷰 창 + **`watcher`(파일 감시 `0.1~0.3s` `BLAKE3` 증분 자동 쿠킹)** + **`bridge` 최소판**(실행 중 `.dds`/`.spirv`/`.data`/`.bank` 무중단 핫리로드) + **`3×4` 연속 프레임 필름스트립 PNG(틱/입력/속도/히트박스 오버레이 & 디버그 AOV 뷰)**.
- **완료 검증 게이트 (Exit Gate):**
  - `StoneAge/resources/` 전체 에셋 스캔·역참조 쿼리·셰이더 리플렉션이 1초대 완료
  - MCP 도구 호출로 텍스처 쿠킹·하이브리드 오디오 분석 JSON 수신 성공
  - `engine_cli atlas` / `tools/visualize_data.py`가 생성한 웹 `Data Atlas` HTML을 브라우저/검증으로 열어 4대 뷰가 정상 렌더링되고 깨진 참조 0건
  - 프리뷰 창이 열린 상태에서 텍스처/데이터 수정 시 수동 쿠킹 없이 `< 0.3s` 내 핫리로드 반영

---

### Phase 2: 순수 CPU `sim_kits` & 몬테카를로 `sim-balance` (GPU 0% 트랙)

- **목표:** GPU 없이 지형·물리·길찾기·이동·자율 AI·시나리오·밸런스 시뮬레이션이 초당 수만 틱으로 돌아가게 합니다.
- **작업 목록 (`sim_world` 확장 + `crates/sim_kits` 내부 모듈 + `engine_pipeline::cook_3d` 지형 사이드카):**
  0. **`Hybrid SimWorld` + `SimPlugin` / `SimSchedule` (`ADR-008`, `ADR-009`):** 고정 8페이즈 스케줄(`InputIngest → PreSimSnap → AiPerception → AiDecision → GameplayRules → MotorAndPhysics → PostSimReconcile → FrameExtract`), 시스템별 런타임 ON/OFF & CPU 타이밍, **`BehaviorRegistry` 전략 핫스왑**, 세대 캐시형 **`TuningParam<T>`**, `Typed World Resources`, `RelationTable`, **`(Tick, PlayerId, InputFrame)` 입력 버퍼**, **`Sim` vs `Cosmetic` 분리**, **`rayon` Read-Only Gather → 정렬 → 순차 Apply**, **Smart Object Affordance 태그**.
  1. `spatial`: `.gltf` 지형 → CPU 이중선형 LOD0 `.hfield`(**`Hole Mask` 동굴 구멍 지원**), `CollisionBVH`, `_camera_collision` 레이어, 대규모/비행 월드용 `ChunkCoord(i32×3) + LocalOffset(f32×3)`, **`WorldCellStreamer` (예측 원뿔 선행 스트리밍 + 물리 바닥 안전 락)**.
  2. `physics` (`rapier3d`): 회전 복합 콜리전, 레이어 마스크, 본-캡슐 히트박스(+FPS 리와인드 스냅샷 슬롯), 속도 게이트 CCD/구름 저항, 제로-할당 더블버퍼 래그돌 솔버(적응형 이터레이션, CoM 토크/채찍질/바운스, 동결 재동기화 스킵, 분리된 IK 팔로워 잠금).
  3. `navigation`: `NavGrid`, dirty-rect `NavBaker`, A* + LOS, `NavAgent`, 고립 구역(`NAV_ISLAND_DETECTED`) 진단기 + **RTS용 `FlowField`/Boids 군집 모듈 슬롯**.
  4. `motor`: **6-DoF 쿼터니언 회전 적분**, 지상·경사·점프·수영·비행(Aerodynamics 슬롯) 이동 물리, `Controller(PlayerId) ↔ Pawn` 분리 및 스프링 암 카메라 충돌(`_camera_collision` + 동굴 천장 클램프) — `BehaviorRegistry`로 런타임 전략 교체 가능.
  5. `agent_ai` (`StoneAge @ 3b7015cf` 최신 6대 서브시스템 분리 이식, 각 파일 `≤ 600 LOC`):
     - `dna`: 선천 생리/기질 DNA + `.data` 상속/핫리로드
     - `synapse` + `interpreter`: 8대 `AffectDrive`, `SynapseEdge`/`ActionSynapseEdge`, 습관화 감쇠, 수면 가지치기, **`LTP`(`_is_permanent`) 영구 강화**
     - `self_monitor`: `InteroceptiveSnapshot`/`ActionEpisodeTrace` **원심 복사 기대 완화량 평가 피드백 루프**
     - `volition`: **`AcceptWarm / AcceptReluctant / Refuse`** + `RecentRefusalState` (반복 요구 저항 & 거절 이유 설명)
     - `utility_scorer` + `play_pattern` + `wardrobe`: 5중 곱셈 융합(`G_cap×M_growth×M_goal×M_mem×M_neural`), 리듬/관성/`Rest Sanctuary`, 플레이어 습관 학습, **개인 옷장/선물 장착 AI**
     - `mind` + `storylet` + `somatic`: 전역 `NpcMind`(`OffMapSimState`, 상처/흉터 외형 각인, 소지품 인계), 밸런스 페이싱 `StoryletDirector`(`AmbientBeat` 핸드오프 vs `ScenarioEpisode`), 전방 FOV 시선/`SplitFaceExpression`/상체 표현/무대사 `?` vs `!` 말풍선 가드.
  6. `scenario` & `coop`: 타임라인·트랙·`ControlMode` 격리 및 다자간 동기화 액션 상태 머신.
  7. **`engine_cli sim-balance`:** 아키타입 상속 순수 텍스트 `game_data`를 읽어 1,000회 병렬 전투/생존/경제 시뮬레이션(TTK, 승률, 자원 고갈 시점)을 0.1~1초 내 JSON 리포트로 출력하고 `Data Atlas` 차트와 연동.
  8. **AI 시간 여행 디버거 & 감각/재미 검증 (`ADR-011` 조기 개통):**
     - `engine_cli replay-debug`: `FlightRecorder` 자동 최소 재현 번들(`WorldSnapshot + InputFrames`) 로드 및 지정 틱 구간 1틱 단위 컴포넌트 Diff 조회.
     - `sim_kits::playtest_eval`: **`LocomotionFeelReport`(입력 지연 틱·코요테/버퍼·`foot_skate_cm_per_sec`·카메라 각속도 스파이크)**, **`ImpactSyncReport`(히트↔히트스톱↔사운드↔VFX↔임펄스 `±16~33ms` 동기화 검증)**, **`PersonaPlaytestBot` 4종(`Novice`/`Aggressive`/`Explorer`/`Optimizer`) + `FunProxyReport`(`Action Entropy`, `Tension Wave`, `offscreen_hit_rate`, 스턴락, `dead_walk_sec`)**.
- **완료 검증 게이트 (Exit Gate):**
  - `cargo test --workspace` (GPU 0%)에서 NPC 50명 × 100,000틱 결정론적 시뮬레이션이 동일 시드에서 바이트 단위 동일 `BLAKE3` 해시 출력
  - `sim-balance`, `replay-debug`(의도적 버그 1건 1틱 Diff 재현), `PersonaPlaytestBot` `FunProxyReport` 결과가 `Data Atlas`에 정상 시각화됨

---

### Phase 3: 선언적 RenderGraph · 조기 룩뎁(Look-Dev) · Slang/GLSL 피처 승격

- **목표:** AI/외부 에셋을 최종 아트 디렉션 셰이딩 아래서 조기에 검수할 수 있도록 **통일 룩뎁/포스트프로세스를 앞당겨** 올리고, 나머지 검증된 렌더링 피처를 `engine_render` 위로 승격합니다.
- **작업 목록 (`crates/engine_render` + `engine_pipeline::cook_3d`):**
  1. `render_graph` & `rhi_vk` 코어: **`RenderFeature` 모듈형 플러그인 트레이트(런타임 패스 토글 & 서브-ms 재컴파일)**, **`L1` `gpu-allocator` VRAM 서브 할당 풀 + 프레임당 업로드 예산**, **`Depth/Thin Prepass(Hi-Z) + GPU-Driven Indirect Culling + Clustered Forward+`**, 자동 `Synchronization2` 배리어, Bindless 텍스처 테이블, CPU 계산 **`Camera-Relative Rendering`**, **Motion Vector + Reversed-Z Depth + Halton Jitter** 출력(DLSS/FSR/XeSS 대응).
  2. **무튀김(Zero-Pop) Seamless LOD 파이프라인 (`ADR-010`):** `SSE` + `±10%` 히스테리시스, **`STBN` 블루노이즈 스크린 도어 디더 크로스페이드**, **`CDLOD` 지형 정점 지오모핑**, `cook_3d`의 **`meshopt` 시임 잠금 `LOD0..3` + 셀 `HLOD` + Octahedral Impostor 베이크**.
  3. 피처 1 — PBR Static, 65-bone Skinned Animation, Master-Pose & **2D `SpriteBatch`/`TileChunk`** (`gltf` 로더, 상/하체 블렌딩, rest-delta 리타게팅, 마스터 포즈 동기화/동적 본 소켓, 후방 반구 에임 감쇠, 분리형 얼굴 아틀라스, 2D/HD-2D 직교 드로우 경로).
  4. 피처 2 — **조기 통일 룩뎁 / 포스트프로세스 & 자연 지형:** 톤매핑, 자동 노출(황혼/야간 밸런스), **16-bit 픽셀아트 후처리 옵션(폴리지 외곽선·디더링)**, `Landscape`(`Hole Mask` + `CDLOD`), `Grass`, `Triplanar`.
  5. 피처 3 — 그림자 · 대기 · 동적 라이팅 · 볼류메트릭 (CSM/DPSM 그림자, `Precomputed Atmosphere` 스카이 프로브, **경량 DDGI-lite Irradiance Probe Grid / GTAO Bent Normal**, **3D Froxel Volumetric Fog/Clouds/God-Rays**, 선택형 `VK_KHR_ray_query`).
  6. 피처 4 — 바다 & 캐릭터/VFX/온디맨드 RT/선택형 3DGS (`FFT Ocean` + 빗방울 파문, `Character Face`, `Stylized FX`, Unlit Emissive `_emissive_*`, **온디맨드 오프스크린 타겟 `DynamicSurfacePass` / `CaveMural`**, **선택형 `GaussianSplatPass` 깊이 공유 노드**, Reverse-Z DoF).
- **완료 검증 게이트 (Exit Gate):**
  - `StoneAge` 대표 씬(숲/해변/캐릭터) `offscreen-shot` 시 전 패스 GPU 타이밍 JSON 자동 수집, 골든 PNG SSIM 회귀 통과, VVL 에러 0건

---

### Phase 4: `blender_addon_v2` (5종 통합 제작) · `mesh.ingest_raw` · Live-Link

- **목표:** 시각화 가능한 5종 데이터(**`mesh`, `model`, `effect(fx)`, `game_scene`, `scenario`**)를 Blender 5.3 한곳에서 결정론적으로 제작·검수하고, **엔진 뷰포트 Live-Link**로 Godot/Unity급 시각 이터레이션을 확보합니다.
- **작업 목록:**
  1. `blender_addon_v2/`: `mesh`/리그, `model`(Dual-Slot/회전 복합 콜리전·레이어 마스크·`_camera_collision`/동적 본 소켓), `effect(fx)`(Geometry Nodes 프리뷰/익스포트), `game_scene`(CPU `.hfield` 동시 추출), `scenario`(타임라인·카메라·액터 트랙) 통합 및 고수준 `re3d.*` 오퍼레이터 제공 (`data.blend` 생성/Override 체인 제거 → 순수 텍스트 `game_data` ID 참조만 유지).
  2. **`mesh.ingest_raw` 파이프라인:** 외부/AI 생성 원시 FBX/GLB → 바닥 중앙 피벗·미터 치수 정규화·자동 디시메이트·PBR 알베도/러프니스 범위 클램프·콜리전/65-bone 웨이트 전이 → **1.75m 기준 캐릭터 실루엣과 함께 찍은 4방향 인게임 셰이더 비교 시트 PNG** 자동 출력.
  3. **Blender ↔ Engine Live-Link:** Blender에서 오브젝트·라이트·FX 파라미터 변경 시 `engine_runtime::bridge`로 열린 프리뷰 창에 즉시 동기화.
  4. `supercollider-mcp` + `.scd` 레시피 → `cook_audio` 하이브리드 `.bank` 무인 빌드 연결.
- **완료 검증 게이트 (Exit Gate):**
  - `blender-mcp`로 5종 샘플(`mesh`/`model`/`fx`/`scene`/`scenario`) 생성·익스포트 및 `mesh.ingest_raw` 4방향 시트 자가 검증 성공
  - Live-Link 실시간 반영 지연 확인 및 하이브리드 `.bank` 무인 빌드·`Data Atlas` 청음 검증 통과

---

### Phase 5: UI 코어 · 폰트 · 순수 Rust 3D 오디오 · 실입력 자동화/워치독

- **목표:** 검증된 선언형 UI 방식을 계승하면서 순수 Rust 3D 오디오와 자동화 QA 워치독을 완성합니다.
- **작업 목록:**
  1. `sim_kits::ui_core` + `engine_render::font`: `SlotMap` 2-Pass 레이아웃, **둥근 부모 렌더 영역 마스크 보존**, 3/9-Slice, 게임패드/마우스 포커스, `query.ui_tree` JSON 덤프, **`swash` 기반 한글 TTF 자동 감지 + 4× 슈퍼샘플 팽창/S-커브 LUT**, Python 프로시저럴 텍스처 스크립트 연동 유지.
  2. `engine_runtime::platform`: `winit` Swapchain 리사이즈/최소화 안전 복구, 커서 그랩 해제 훅, 멀티 게임패드 리바인딩, **`Sim ↔ Render` 2-Frame Ring 멀티스레딩 파이프라이닝 & Vulkan Dedicated Transfer Queue 무중단 스트리밍 스왑**.
  3. `engine_runtime::audio`: `kira`/`cpal` 3D 공간 오디오 런타임, 공간 인스턴스 업데이터, 버스 라우팅, 하이브리드 `.bank` 로더(`ADR-003`).
  4. `engine_runtime::bridge`, `net` & `engine_cli`: Phase 2에서 개통한 **페르소나 봇·`ImpactSync`/`LocomotionFeel`·`FlightRecorder` 워치독을 실입력/스왑체인/오디오/UI 풀 런타임에 승격 연결**(스왑체인 PNG 캡처, 노-치트 시나리오 러너), 및 선택형 **3rd-Party `quinn` QUIC / `renet` / `ggrs` 멀티플레이 & 보안 업로드 검증**.
- **완료 검증 게이트 (Exit Gate):**
  - 실입력 시나리오 러너 + 워치독이 실행 중인 게임에서 이동/상호작용/UI/핫리로드/스왑체인 캡처를 크래시·VVL 경고 없이 통과
  - **4-Lane 스트리밍 스트레스 테스트** (고속 비행/텔레포트 셀 전환 시 Transfer 스톨 `0ms`, RAM 백프레셔/OOM 위반 `0건`, 바닥 낙하 `0건`, VVL 에러 `0건`) 통과

---

### Phase 6: `studio_web` 실시간 튜닝 스튜디오 & `game_next`

- **목표:** Phase 1의 `Data Atlas`를 WebSocket 양방향 실시간 튜닝 보드로 확장하고 차기작 버티컬 슬라이스를 올립니다.
- **작업 목록:**
  1. `studio_web/`: JSON Schema 자동 생성 슬라이더·커브 에디터, A/B 프리셋 즉시 전환 보드, 밸런스·성능 리포트 통합.
  2. `crates/game_next`: 차기작 고유 아이템·경제·전투/생활 규칙·`UtilityBrain` 액션·스토리렛을 순수 텍스트 `game_data` + `domain` 모듈로 작성.
- **완료 검증 게이트 (Exit Gate):**
  - 차기작 첫 버티컬 슬라이스가 인터랙티브 60~120fps 실행, 1,000회 병렬 `sim-balance` 리포트, `Data Atlas` 확인, MCP 에셋 추가 및 골든 프레임 회귀 검증 전 루프 통과
