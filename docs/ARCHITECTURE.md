# ubuntunux-engine 아키텍처 설계서 (v2)

본 문서는 `ubuntunux-engine`의 핵심 설계 원칙, 확정된 아키텍처 의사결정(ADR), **9-크레이트 4계층 토폴로지**, **리소스 제작 3원화 & 웹 브라우저 데이터 시각화(`Data Atlas`)**, 기존 자산(`RustEngine3D` ~6.7만 줄 + `StoneAge` ~17.5만 줄) 이식 매핑, 그리고 핵심 데이터 경계 규격을 정의합니다.

> **핵심 설계 대원칙: 이중 닫힌 루프 (Dual Closed-Loop)**
> AI 에이전트가 코드와 에셋을 감으로 통째로 생성하지 않고, **① 리소스 제작·쿠킹·시각화 루프(`engine_cli mcp-asset` + `Data Atlas`)**와 **② 결정론적 시뮬레이션·렌더링 실행 루프(`engine_runtime::bridge` + Zero-Step Auto-Cook Watcher)** 양쪽 모두에서 **정량 검증 수치(JSON) + 시각/청각 지표 + Dry-run/롤백 안전장치**를 즉시 돌려받도록 설계합니다.

---

## 0. 업스트림 기준선 & 이식 전 재분석 프로토콜

`https://github.com/ubuntunux/RustEngine3D` 및 `https://github.com/ubuntunux/StoneAge`는 계속 진화하므로, 모든 기능 이식 작업은 착수 전 [`AGENTS.md`](../AGENTS.md)의 **Pre-Port Upstream Re-Audit**를 수행하여 본 문서와 [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md)를 최신 코드 기준으로 동기화합니다.

| 업스트림 저장소 | 감사 일자 | 기준선 커밋 SHA (로컬/원격 일치) | Rust 소스 규모 |
| :--- | :---: | :--- | :---: |
| `RustEngine3D` | `2026-12-27` | `aa6dab07` (`aa6dab07e6e883c62c1cee9deabe77c1bd4902ca`) | `67,047 LOC` |
| `StoneAge` | `2026-12-27` | `3b7015cf` (`3b7015cfe64758ebcf11e838d39e18a4b85cfd19`) | `174,878 LOC` |

**`2026-12-20` → `2026-12-27` 주요 변경 사항 (반영 완료):**
- **`rapier3d = "0.36"` 물리 서브시스템 신설** (`RustEngine3D/src/physics/{world,ragdoll,collision_shape,coord,debug_draw}.rs`): 회전 복합 콜리전·레이어 마스크(`_camera_collision`), 이중선형 LOD0 `HeightField`, 본-캡슐 히트박스, 속도 게이트 CCD 및 완만한 경사 구름 저항, 제로-할당 더블버퍼 래그돌 솔버(적응형 이터레이션, CoM 토크/채찍질/바운스, 동결 래그돌 재동기화 스킵, 분리된 IK 팔로워 잠금)
- **마스터 포즈 스켈레탈 동기화 & 동적 본 소켓** (`aa6dab0` / `4ef5c0fd`): 모듈러 캐릭터 장비/악세서리 슬롯 동기화, `socket.rs`, 후방 반구 본 에임 감쇠, rest-delta 사전 계산 비율 보존 리타게팅, 분리형 얼굴 아틀라스
- **실입력 자동화 플레이테스트 & 워치독** (`src/game_module/automation/{mod,watchdog}.rs`, `scripts/playtest_runner.py`): Dev TCP 하네스, 스왑체인 PNG 캡처, 커서 그랩 해제 훅, 노-치트 시나리오 러너 및 폴리싱 워치독
- **렌더링 · UI · 폰트 · 오디오 고도화:** 온디맨드 오프스크린 타겟 & 1-패스 스탬프 재구성(`render_cave_wall_mural.rs`), Unlit Emissive 포워드 패스(`_emissive_intensity`/`_emissive_color`), 16-bit 픽셀아트 후처리 모드, 빗방울 바다 파문, 공간 오디오 인스턴스 업데이터, UI 둥근 부모 렌더 영역 마스크 보존, `DynamicFontAtlas` 한글 TTF 자동 감지(`swash`) 및 4× 슈퍼샘플 팽창 + S-커브 LUT, 스프링 암 카메라 충돌(`_camera_collision` + 동굴 천장), NPC 자기관찰 피드백·자발적 거절·스토리렛 안무 조율

---

## 1. 전체 시스템 통합 아키텍처 (3-Domain Authoring + Dual Closed-Loop)

```mermaid
flowchart TD
    subgraph Authoring["3-Domain Authoring Plane"]
        AI["AI Coding & Technical Artist Agent"]
        D1["Domain 1: Blender 5.3 (blender_addon_v2 + blender-mcp)\nmesh / model / effect(fx) / game_scene / scenario"]
        D2["Domain 2: Schema Text (JSON/TOML)\ngame_data / .matinst / .bank (Foley + .scd) / l10n"]
        D3["Domain 3: Declarative UI\nSlotMap 2-Pass Code/Data + Python Texture Scripts"]
        SCMCP["supercollider-mcp (.scd NRT Synthesis)"]
        IMGGEN["Image / PBR Texture Generator"]
    end

    subgraph Factory["Layer 3: engine_pipeline & Web Data Atlas"]
        WATCH["Zero-Step Auto-Cook Watcher (BLAKE3, 0.1-0.3s)"]
        GRAPH["asset_db: Manifest, Tag Catalog & Reverse DAG (--impact)"]
        COOK_3D["cook_3d: mesh.ingest_raw / 65-bone / .hfield"]
        COOK_TEX["cook_tex: PBR Audit / ORM Pack / BCn DDS"]
        COOK_AUD["cook_audio: Hybrid Foley + .scd NRT / LUFS & Loop Analyzer"]
        COOK_SHD["cook_shd: Slang (slangc) + GLSL (glslang) -> SPIR-V + spirq"]
        ATLAS["Data Atlas (tools/visualize_data.py / engine_cli atlas)\nStatic HTML or Local Web Browser Viewer"]
    end

    subgraph Runtime["9-Crate Rust Engine Workspace"]
        SIM["Layer 1: sim_world & sim_kits\n(spatial, physics, nav, motor, ai, scenario, coop, ui_core)"]
        PKT["RenderFramePacket (core_schema)"]
        REND["Layer 2: engine_render\n(Vulkan 1.3 RHI, RenderGraph, SPIR-V, Font, Passes)"]
        RT["Layer 2: engine_runtime\n(winit Platform, kira/cpal 3D Audio, Bridge, Live-Link)"]
        STUDIO["studio_web (Phase 6: Live WebSocket Sliders & A/B Evals)"]
    end

    AI <--> D1
    AI <--> D2
    AI <--> D3
    AI <--> SCMCP
    AI <--> IMGGEN

    D1 --> COOK_3D
    D1 -. "Blender Live-Link" .-> RT
    D2 --> WATCH
    D3 --> WATCH
    IMGGEN --> COOK_TEX
    SCMCP --> COOK_AUD

    WATCH --> GRAPH
    COOK_3D --> GRAPH
    COOK_TEX --> GRAPH
    COOK_AUD --> GRAPH
    COOK_SHD --> GRAPH
    GRAPH --> ATLAS
    SIM -. "sim-balance JSON" .-> ATLAS

    GRAPH --> SIM
    GRAPH --> REND
    GRAPH --> RT
    SIM --> PKT --> REND
    RT <--> SIM
    RT <--> REND
    STUDIO <--> RT
```

---

## 2. 6대 아키텍처 핵심 불변식 (6 Core Invariants)

1. **Zero Lifetime Infection & No Global Pointers**
   - 기존 `engine_service_locator.rs` / `game_service_locator.rs`의 `static mut` 포인터와 매니저 전반의 `'a` 라이프타임 전염을 전면 폐기합니다.
   - 모든 엔티티·위젯·에셋 참조는 `Copy + Eq + Hash + Serialize + Deserialize + JsonSchema + 'static`을 만족하는 강타입 Generational Handle(`Handle<T>`, `EntityId`, `WidgetId`) 및 128-bit BLAKE3 `AssetGuid`로 통일합니다.
   - 워크스페이스 루트에서 `[workspace.lints.rust] unsafe_code = "forbid"`를 강제하며, 향후 `engine_render` 내부 Vulkan FFI 경계 모듈에만 예외적으로 허용 범위를 최소화합니다.

2. **World-as-Value & Strict Sim/IO Split**
   - 모든 게임·월드 상태는 단일 `SimWorld` 값 안에 존재하며, Layer 0(`core_*`)와 Layer 1(`sim_world`, `sim_kits`)은 **GPU·윈도우·오디오·파일시스템·OS 시계 의존성 0%**를 유지합니다.
   - `clippy.toml`에서 `std::time::Instant::now`와 `std::time::SystemTime::now`를 금지 메서드로 등록하여 결정론 오염을 정적 검사로 차단합니다.
   - `SimWorld`는 `Clone` / `snapshot()` / `restore()` / `dry_run()`을 기본 제공해 초고속 병렬 밸런스 시뮬레이션(`sim-balance`)과 원클릭 롤백을 지원합니다.

3. **CPU-First Spatial Authority**
   - GPU 렌더 패스에 결합되어 있던 `CaptureHeightMap` 의존성을 해체합니다.
   - Blender 익스포트/쿠킹 단계에서 CPU `HeightField`(`.hfield`)와 `CollisionBVH` 사이드카를 생성하여, 헤드리스 시뮬레이션에서도 이동·점프·시선·네비게이션·물리가 100% 동일하게 작동합니다.

4. **Unified Command/Query Bus & Code-First Schema**
   - 인게임 콘솔, `Data Atlas`, `studio_web`, 자동화 테스트, AI MCP 에이전트가 동일한 `EngineCommand` / `EngineQuery` / `Diagnostic` / `RenderFramePacket` 타입을 공유합니다.
   - 모든 프로토콜 타입은 `core_schema`에 배치하고 `schemars::JsonSchema`를 파생하여, `engine_cli dump-schemas`로 JSON Schema를 단일 진실 원천(Single Source of Truth)에서 자동 생성합니다.

5. **Declarative RenderGraph & Universal SPIR-V Reflection (Slang-First + Legacy GLSL Dual Ingest)**
   - `engine_render`는 오직 **SPIR-V 바이너리와 `spirq` 리플렉션 메타데이터**만 소비하며, Vulkan 1.3(`DynamicRendering`, `Synchronization2`, Bindless)으로 동작합니다.
   - **신규/코어 셰이더는 Slang(`*.slang` → `slangc`)으로 작성**하고, 이미 검증된 `StoneAge`의 **기존 `.glsl` 셰이더(`150`개: 대기, 바다, 16-bit 픽셀아트, 폰트, FX, 후처리)는 `glslangValidator` → SPIR-V로 병행 흡수**하여 재작성 대기 없이 즉시 동등 비주얼을 확보합니다.
   - `spirq`가 PushConstant `128B` 초과, `mat3` 16B 정렬 불일치, 바인딩 불일치를 쿠킹 시점에 원천 차단합니다.

6. **Small-File (`≤ 600 LOC`) & Cohesive 9-Crate 4-Layer DAG**
   - AI 컨텍스트 효율과 증분 빌드 속도를 위해 **단일 Rust 소스 파일 ≤ 600줄**을 유지합니다.
   - 단, Rust의 Orphan Rule 래퍼 폭증과 크레이트 간 배선 마찰을 막기 위해 과분할(25개)을 피하고 **9개 도메인 크레이트(`Layer 0 → Layer 1 → Layer 2 → Layer 3` 단방향 DAG)**로 응집성 있게 구성합니다.

---

## 3. 확정 아키텍처 의사결정 기록 (ADR-001 ~ ADR-006)

| ID | 주제 | 결정 사항 | 근거 및 영향 |
| :--- | :--- | :--- | :--- |
| **ADR-001** | 레포지토리 분리 & 픽스처 마운트 | 독립 Git 레포 `/mnt/Workspace/ubuntunux-engine`에서 개발하고, `/mnt/Workspace/StoneAge/resources`는 **읽기 전용 입력 픽스처**로만 참조 | `StoneAge` 프로덕션 안정성을 전혀 훼손하지 않으면서 실전 3D/오디오/셰이더 에셋을 첫날부터 회귀/교차 검증에 활용 |
| **ADR-002** | 셰이더 프론트엔드 (개정) | **SPIR-V 단일 백엔드 + Slang-First / 기존 GLSL 병행 인제스트** (`*.slang` → `slangc`, 기존 `*.glsl` → `glslangValidator`, 공통 `spirq` 리플렉션 검증) | Slang의 모듈화·장기 AI 생산성을 취하면서, `StoneAge`의 검증된 150개 고급 셰이더를 재작성 지연 0일로 즉시 재사용 |
| **ADR-003** | 오디오 런타임 & 파이프라인 | **순수 Rust 오디오 스택(`kira` / `cpal` 3D 믹서)** + **하이브리드 레이어 `.bank`(실음원 Foley + SuperCollider `.scd` NRT 합성)** | 외부 `SDL2_mixer` DLL 제거, 크로스 플랫폼/헤드리스 단순화, 순수 합성음의 이질감을 실음원 트랜지언트 레이어로 보완 |
| **ADR-004** | `SimWorld` 스토리지 기반 | **`hecs` (`0.11`) + `slotmap` (`1.1`) + `ComponentRegistry`** 래핑 구조 | `EntityTable`(정규화된 오름차순 슬롯 순회)과 `BTreeMap` 기반 `ComponentRegistry`로 `Clone`, `dry_run`, 원클릭 롤백, 바이트 단위 동일 `BLAKE3` 상태 해시 보장 |
| **ADR-005** | 구현 및 협업 프로세스 | **AI 주도 구현·자동 검증 + 마일스톤 아키텍처 브리핑 & 리뷰** | 보일러플레이트/배관/테스트 작성 속도를 극대화하되, 매 단계 완료 시 핵심 계약·불변식·검증 결과를 브리핑하여 사용자의 아키텍처 장악력 유지 |
| **ADR-006** | 리소스 제작 3원화 & 9-크레이트 통합 | **① Blender(`mesh`/`model`/`effect(fx)`/`game_scene`/`scenario`) · ② 스키마 텍스트 + 웹 브라우저 데이터 시각화(`Data Atlas`) · ③ 선언형 UI(`SlotMap` + Python 텍스처 스크립트)** 및 **9-크레이트 도메인 통합** | 3D·공간·타임라인은 Blender 시각 뷰포트에서 작업하고, 비공간 `game_data`/메타데이터는 Blender 없이 초고속 텍스트 편집 + 웹 시각화(`Data Atlas`)로 처리하여 개인 개발 이터레이션·퀄리티·AI 효율 극대화 |

---

## 4. 4계층 9-크레이트 Cargo Workspace 토폴로지 & 이식 매핑

### 4.1 전체 워크스페이스 구조 (9개 도메인 크레이트 + 보조 툴링)

```text
ubuntunux-engine/
├── Cargo.toml
├── clippy.toml
├── rustfmt.toml
├── AGENTS.md
├── docs/
│   ├── ARCHITECTURE.md
│   └── IMPLEMENTATION_PLAN.md
├── crates/
│   ├── [Layer 0: Foundation — OS/IO/GPU 의존성 0%, unsafe_code = "forbid"]
│   │   ├── core_ids            # [구현 완료] Handle<T>, HandleAllocator, HandleArena, AssetGuid
│   │   ├── core_math           # [구현 완료] LH/YZX 수학, Reversed-Z 카메라, Transform, Aabb/Obb, SeededRng
│   │   └── core_schema         # [구현 완료] EngineCommand, EngineQuery, Diagnostic, Tuning, RenderFramePacket
│   │
│   ├── [Layer 1: Pure Sim & Gameplay Kits — GPU/Window/Audio/IO 의존성 0%]
│   │   ├── sim_world           # [구현 완료] hecs + slotmap + ComponentRegistry, Snapshot/DryRun/BLAKE3 Hash
│   │   └── sim_kits            # [예정] 내부 모듈로 응집:
│   │       ├── spatial         #   CPU HeightField(LOD0 bilinear), Static/Dynamic BVH, Collision, Raycast
│   │       ├── physics         #   rapier3d 브릿지: 복합 회전 콜리전, 본-캡슐 히트박스, 더블버퍼 래그돌, 아이템 CCD
│   │       ├── navigation      #   NavGrid, dirty-rect NavBaker, A* + LOS, NavAgent, 고립 구역 진단
│   │       ├── motor           #   3D 지상/경사/점프/수영 모터 & 스프링 암 카메라(_camera_collision/천장)
│   │       ├── agent_ai        #   UtilityBrain, 자기관찰 피드백, 자발적 거절, NpcMind, Neural, Storylet 조율
│   │       ├── scenario        #   Timeline, Track, 컷신/액터 ControlMode 격리
│   │       ├── coop            #   다자간 동기화 액션 슬롯 & 포즈 핸드오버 상태 머신
│   │       └── ui_core         #   SlotMap 2-Pass 위젯 트리, 둥근 부모 영역 마스크 보존, 포커스, 로컬라이제이션
│   │
│   ├── [Layer 2: Engine Render & Runtime Shell]
│   │   ├── engine_render       # [예정] rhi / rhi_vk(DynamicRendering, Sync2, Bindless, Offscreen/Swapchain 캡처, GpuProfiler)
│   │   │                       #        render_graph, passes/*(Master-Pose/소켓, 온디맨드 RT/Mural, Emissive, PixelArt, Ocean, Atmosphere, Landscape, Grass, FX), font(한글 자동감지·4x dilation)
│   │   └── engine_runtime      # [예정] platform(winit, 커서 그랩 해제, 멀티 게임패드, 스트리머), audio(kira/cpal 3D + 공간 인스턴스),
│   │                           #        watcher(Zero-Step 자동 증분 쿠킹 감시자), bridge(MCP/JSON-RPC/WebSocket, Blender Live-Link, 실입력 자동화/워치독, 핫리로드)
│   │
│   └── [Layer 3: Pipeline, CLI & Game]
│       ├── engine_pipeline     # [예정] asset_db(BLAKE3 manifest/태그/역참조 DAG), cook_3d(mesh.ingest_raw/.hfield),
│       │                       #        cook_tex(PBR/ORM/BCn DDS), cook_audio(Hybrid Foley+.scd NRT/LUFS/루프 분석),
│       │                       #        cook_shd(Slang+GLSL->SPIR-V+spirq), atlas(Data Atlas JSON/HTML 생성기)
│       ├── engine_cli          # [Phase 0-A 구현] dump-schemas / headless-sim / inspect-fixtures (+ 향후 offscreen-shot, mcp-asset, atlas, sim-balance)
│       └── game_next           # [예정] 차기작 도메인 모듈(domain, Headless 가능) + 실행 진입점(app)
│
├── shaders/                    # [예정: Phase 0-B] Slang(*.slang) 신규 모듈 & 검증된 GLSL(*.glsl) 병행 폴더
├── tools/
│   └── visualize_data.py       # [예정: Phase 1] 비-Blender 텍스트 데이터/오디오/에셋 그래프 웹 브라우저 Data Atlas 생성·서버
├── blender_addon_v2/           # [예정: Phase 4] mesh/model/effect(fx)/game_scene/scenario 통합 Blender 5.3 애드온 + Live-Link
└── studio_web/                 # [예정: Phase 6] Data Atlas를 WebSocket 실시간 튜닝 슬라이더·커브·A/B 보드로 확장
```

### 4.2 현행 코드베이스(`RustEngine3D` + `StoneAge`) 이식 판정 매트릭스

| 도메인 | 현행 소스 위치 | 판정 | 이식 목적지 및 변경 핵심 |
| :--- | :--- | :---: | :--- |
| **수학 / 충돌 / 높이맵** | `RustEngine3D/src/utilities/math.rs`, `collision.rs`, `height_map.rs` | **이식** | `core_math`(완료), `sim_kits::spatial` (GPU 캡처 제거, 이중선형 LOD0 `.hfield` & `_camera_collision` 레이어) |
| **물리 / 래그돌 / 본 히트박스** | `RustEngine3D/src/physics/{world,ragdoll,collision_shape,coord,debug_draw}.rs` (`rapier3d 0.36`) | **이식** | `sim_kits::physics` (복합 회전 콜리전, 동적 아이템 속도 게이트 CCD/구름 저항, 제로-할당 더블버퍼 래그돌) |
| **네비게이션 전체** | `StoneAge/src/game_module/navigation/*` | **이식** | `sim_kits::navigation` (전역 호출 제거, `HeightField` 트레이트 주입) |
| **자율 AI / 기억 / 스토리렛** | `utility_brain/*`, `npc_mind/*`, `neural/*`, `storylet_director/*` | **분리 이식** | `sim_kits::agent_ai` (자기관찰 피드백, 자발적 거절, 스토리렛 안무 조율 포함 범용 코어 추출) |
| **시나리오 / 협동 액션** | `scenario_timeline.rs`, `scenario_director.rs`, `coop_actions/*` | **분리 이식** | `sim_kits::{scenario,coop}` (`ControlMode` 일반화; 3D 타임라인 저작은 `blender_addon_v2` 유지) |
| **캐릭터 모터 / 카메라 / 입력** | `controller.rs`, `game_input.rs`, `game_option.rs` | **이식** | `sim_kits::motor` (스프링 암 카메라 + `_camera_collision`/천장), `engine_runtime::platform` (커서 그랩 해제 훅) |
| **마스터 포즈 & 동적 소켓/장비** | `animation.rs`, `socket.rs`, `scripts/{add_character_sockets,separate_humanoid_meshes}.py` | **이식** | `engine_render::passes` (마스터 포즈 동기화, 동적 본 소켓, 후방 반구 에임 감쇠, rest-delta 리타게팅, 분리형 얼굴 아틀라스) |
| **환경 & 특수 렌더 패스** | `precomputed_atmosphere.rs`, `fft_ocean.rs`, `StoneAge/src/render_pass/*` | **승격 이식** | `engine_render::passes` (GLSL→SPIR-V 즉시 흡수 후 핵심 패스만 점진 Slang화; 빗방울 파문·노출 밸런스 포함) |
| **온디맨드 오프스크린 타겟 & 신규 패스** | `render_cave_wall_mural.rs`, Unlit Emissive, 16-bit 픽셀아트 후처리 | **승격 이식** | `engine_render::passes` (`DynamicSurfacePass` 1-패스 스탬프, `_emissive_*`, 픽셀아트 디더링/외곽선 조기 룩뎁) |
| **폰트 / 텍스처 쿠커** | `dynamic_font_atlas.rs`, `texture_cooker.rs` | **이식** | `engine_render::font` (한글 TTF 자동 감지 + 4× 팽창/S-커브 LUT), `engine_pipeline::cook_tex` |
| **자동화 플레이테스트 & 워치독** | `StoneAge/src/game_module/automation/{mod,watchdog}.rs`, `scripts/playtest_runner.py` | **승격 이식** | `engine_runtime::bridge` / `engine_cli` (실입력 자동화, 폴리싱 워치독, 스왑체인 PNG 캡처, 노-치트 시나리오) |
| **UI 레이아웃 & 위젯** | `RustEngine3D/src/scene/ui/*`, `StoneAge/src/game_module/widgets/*`, `scripts/generate_style_d_*.py` | **현행 유지 + 개선** | `sim_kits::ui_core` (2-Pass + 둥근 부모 마스크 보존, `*mut` → `SlotMap`, Python 프로시저럴 텍스처 생성 유지) |
| **Vulkan 컨텍스트** | `RustEngine3D/src/vulkan_context/*` | **재설계** | `engine_render::rhi_vk` (`GpuProfiler` 핵심 계승, Vulkan 1.3 + Bindless + 스왑체인 PNG 캡처 슬림화) |
| **오디오 런타임 & 파이프라인** | `RustEngine3D/src/audio/audio_manager.rs` (`SDL2_mixer`), `source_assets/supercollider/*.scd` | **재설계** | `engine_runtime::audio` (`kira`/`cpal` 3D + 공간 업데이터), `engine_pipeline::cook_audio` (Foley + `.scd` NRT 하이브리드) |
| **3D/모델/FX/씬/시나리오 저작기** | `rust_engine_3d_asset_manager/*` (`effect_editor.py`, `scenario_editor.py`, `export_game_data.py`) | **고도화 이식** | `blender_addon_v2/` (`re3d.*` 고수준 API + `mesh.ingest_raw` + Live-Link) |
| **`data.blend` 비공간 게임 데이터** | `externals/game_data/data/data.blend` Library Override 체인 | **탈-Blender 전환** | 스키마 기반 텍스트(JSON/TOML, 아키타입 상속) + **`tools/visualize_data.py` 웹 `Data Atlas`** |
| **전역 로케이터 / 거대 매니저** | `engine_service_locator.rs`, `game_service_locator.rs`, `engine_core.rs`, `scene_manager.rs`, `collada_loader.rs` | **폐기** | `SimWorld` + `RenderFramePacket` + `Handle<T>` 구조로 완전 대체 |

---

## 5. 핵심 데이터 경계 규격

### 5.1 강타입 Generational Handle & BLAKE3 AssetGuid (`core_ids`)
- `Handle<T>`는 `PhantomData<fn() -> T>`를 사용해 `T`에 trait bound 없이 `Copy + Eq + Ord + Hash + Serialize + Deserialize + JsonSchema`를 만족합니다.
- `AssetGuid`는 논리 경로(`\` → `/`, 선행 `./`·`/` 제거) 또는 파일 바이트의 `BLAKE3` 해시 상위 16바이트(128-bit)이며 JSON/MCP/Web 경계에서 **32자리 소문자 hex 문자열**로 직렬화합니다.

### 5.2 좌표계 규약 (`core_math`)
- **월드/뷰 공간:** Left-Handed Y-Up (`+X` Right, `+Y` Up, `+Z` Forward), Front-Face `CLOCKWISE`.
- **오일러 회전 순서:** Intrinsic **Y-Z-X** (`R = R_y(yaw) * R_z(roll) * R_x(pitch)`), 스케일 정규화 분해.
- **Vulkan 클립 공간:** Y-Flipped + **Reversed-Z** (`near → 1.0`, `far → 0.0`).
- **glTF RH → LH 변환:** 정적 행렬 `F * M`, 본 TRS 유사 변환 `F * M * F` (`det > 0` 유지). AABB는 Arvo 변환 사용.

### 5.3 프로토콜 및 프레임 추출 경계 (`core_schema`)
- `RenderFramePacket`을 `core_schema`(Layer 0)에 두어 `sim_world`(Layer 1)가 렌더 크레이트 의존 없이 직접 생산합니다.
- `EngineCommand`, `EngineQuery`, `Diagnostic`, `TuningParamDescriptor`, `RenderFramePacket` 모두 `schemars::JsonSchema`를 파생합니다.

### 5.4 결정론적 `SimWorld` 내부 구조 (`sim_world`)
- `EntityTable`: `slotmap::SlotMap` + `EntityId ↔ hecs::Entity` + min-index 프리 리스트로 복제/스냅샷 복원 후 동일 ID·할당 순서 보장.
- `ComponentRegistry`: `BTreeMap` 등록으로 복제·JSON 조회·부분 패치·`BLAKE3` 해시 순서 고정 (`-0.0 → +0.0` 정규화 포함).

---

## 6. 리소스 제작 3원화 & 웹 브라우저 데이터 시각화 (`Data Atlas`)

| 도메인 | 포함 대상 | 저작 도구 (단일 진실 원천) | 사람 시각화 · 검수 방식 | AI 품질·이터레이션 안전장치 |
| :--- | :--- | :--- | :--- | :--- |
| **Domain 1: 3D · 공간 · 타임라인** | `mesh`, `animation_layers`, `model`(콜리전·소켓·머티리얼 슬롯), `effect(fx)`, `game_scene`, `scenario` | **Blender 5.3** (`blender_addon_v2` + `blender-mcp`) | Blender 뷰포트 + **엔진 Live-Link 창** + 4방향 턴어라운드 시트 PNG | `re3d.inspect_blend_health`, `re3d.validate_humanoid_rig`, `mesh.ingest_raw`(피벗·스케일·디시메이트·PBR 클램프·1.75m 실루엣 비교), `.hfield` 동시 추출 |
| **Domain 2: 비공간 데이터 · 메타데이터** | 캐릭터/아이템/무기/프롭 스탯, 아키타입 상속, `ai_profiles`, 레시피/테크트리, 스폰 테이블, 스토리렛, EN/KR 로컬라이제이션, `.matinst`, `.bank`(Foley+`.scd`), `asset_manifest`/태그 | **순수 텍스트 JSON/TOML** (`data.blend` 폐지) + `supercollider-mcp` `.scd` | **`tools/visualize_data.py` & `engine_cli atlas`** (웹 브라우저 `Data Atlas`) | JSON Schema 검증, 아키타입 상속, `sim-balance` 1,000회 병렬 몬테카를로 리포트, **Foley+`.scd` NRT 하이브리드 레이어**, LUFS/TruePeak/3대역/루프 클릭 정량 분석 |
| **Domain 3: UI** | 레이아웃, 위젯 트리, 스타일, UI 텍스처 | **`sim_kits::ui_core` 선언형 코드/데이터** + Python 프로시저럴 텍스처 스크립트 | `query.ui_tree` JSON 덤프 + 라이브 핫리로드 프리뷰 창 | `SlotMap` 2-Pass 레이아웃, 둥근 부모 마스크 보존, 한글 TTF 자동 감지 + 4× 팽창/S-커브 LUT |

### 웹 브라우저 `Data Atlas` 핵심 뷰 (Phase 1 구축, 서버리스 정적 HTML 및 로컬 서버 겸용)
1. **에셋 갤러리 & 역참조 그래프 뷰:** 썸네일/턴어라운드 PNG, 삼각형/본/콜리전/VRAM 배지, 태그 필터 검색, 수정 시 영향 범위(`--impact`) 인터랙티브 DAG 그래프.
2. **게임 데이터 & 밸런스 뷰:** 아키타입 상속 트리, 아이템/스킬/프롭 비교 테이블, 테크·레시피·스토리렛 노드 그래프, Utility AI 응답 커브 플롯, `SimWorld sim-balance` TTK/승률/자원 소모 차트.
3. **오디오 오디션 & 음향 분석 뷰:** `<audio>` 즉시 재생, 파형 및 루프 Zero-Crossing 경계 확대 그래프, 3대역 스펙트럼·LUFS/TruePeak 게이지, 원본 `.scd` 레시피 열람.
4. **로컬라이제이션 & 진단 보드:** EN/KR 키 병렬 대조표 및 `Diagnostic`(Error/Warning/Info + `fix_hint`) 필터 보드.

---

## 7. SPIR-V 셰이더 파이프라인 규격 (`ADR-002` 개정)

- **단일 백엔드:** `engine_render`는 `.spirv`와 `spirq` 리플렉션 JSON만 읽습니다.
- **Slang-First (`shaders/slang/`):** 신규/코어 셰이더는 `*.slang` → `slangc -target spirv -profile spirv_1_5 -matrix-layout-column-major` → `.spirv` + `spirq` 리플렉션 검증으로 컴파일합니다.
- **기존 GLSL 병행 (`shaders/glsl/`):** `StoneAge`의 검증된 기존 GLSL 셰이더(`150`개)는 `glslangValidator -V` → `.spirv` + 동일한 `spirq` 리플렉션 검증으로 즉시 재사용합니다.
- **공통 쿠킹 불변식:** PushConstant 블록 크기 `≤ 128 bytes`, `mat3` 16B 정렬 경계, 디스크립터 바인딩 테이블 정합성 자동 검사.
- **환경 준비 (`Phase 0-B` 첫 작업):** 시스템 Vulkan SDK(`1.3.290.0`)의 `glslangValidator`는 바로 사용 가능하며, `slangc`는 공식 릴리스 바이너리를 고정 버전으로 설치해 `SLANGC` 환경 변수/`PATH` 체크를 `engine_pipeline::cook_shd`에 포함합니다.
