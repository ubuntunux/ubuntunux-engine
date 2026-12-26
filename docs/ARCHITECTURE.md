# ubuntunux-engine 아키텍처 설계서

본 문서는 `ubuntunux-engine`의 핵심 설계 원칙, 확정된 아키텍처 의사결정(ADR), 4계층 크레이트 토폴로지, 기존 자산(`RustEngine3D` ~6.1만 줄 + `StoneAge` ~14.0만 줄) 이식 매핑, 그리고 핵심 데이터 경계 규격을 정의합니다.

> **핵심 설계 대원칙: 이중 닫힌 루프 (Dual Closed-Loop)**
> AI 에이전트가 코드와 에셋을 감으로 통째로 생성하지 않고, **① 리소스 제작·쿠킹 루프(`engine_cli mcp-asset`)**와 **② 결정론적 시뮬레이션·렌더링 실행 루프(`engine_bridge`)** 양쪽 모두에서 **정량 검증 수치(JSON) + 시각/청각 지표 + Dry-run/롤백 안전장치**를 즉시 돌려받도록 설계합니다.

---

## 1. 전체 시스템 통합 아키텍처

```mermaid
flowchart TD
    subgraph Authoring["AI & Authoring Plane (External MCPs)"]
        AI["AI Coding & Technical Artist Agent"]
        BMCP["blender-mcp (Blender 5.3 + Addon v2)"]
        SCMCP["supercollider-mcp (Procedural Audio Synth)"]
        IMGGEN["Image / PBR Texture Generator"]
    end

    subgraph Factory["MCP Resource Factory (engine_cli mcp-asset)"]
        GRAPH["Asset Knowledge Graph & Tag Catalog"]
        DRY["Dry-Run Impact & Budget Gatekeeper"]
        COOK_3D["3D / Rig / Anim / HeightField Cooker"]
        COOK_TEX["PBR Validator & BCn DDS Cooker"]
        COOK_AUD["Audio DSP Analyzer (LUFS/Loop) & Bank Cooker"]
        COOK_SHD["Slang Compiler (slangc) & SPIR-V Reflector"]
    end

    subgraph Cooked["Content-Addressed Runtime Store"]
        PAK["Cooked Assets (.mesh .dds .ogg .bank .spirv .hfield .data + asset_manifest.json)"]
    end

    subgraph Runtime["Rust Engine Workspace (3-Mode Runtime)"]
        SIM["Layer 1: Pure SimWorld & Gameplay Kits (Headless 10,000x Tick)"]
        PKT["RenderFramePacket (Immutable Frame Extract in core_schema)"]
        RG["Layer 2: Declarative RenderGraph & Vulkan 1.3 RHI"]
        AUD["Layer 2: Pure-Rust 3D Audio (kira / cpal)"]
        BRG["engine_bridge (JSON-RPC / WebSocket / MCP / Hot-Reload)"]
        STUDIO["Web Micro-Studio (Feel/Look Sliders & A/B Evals)"]
    end

    AI <--> BMCP
    AI <--> SCMCP
    AI <--> IMGGEN
    AI <--> DRY
    AI <--> BRG

    BMCP --> COOK_3D
    IMGGEN --> COOK_TEX
    SCMCP --> COOK_AUD

    DRY --> GRAPH
    COOK_3D --> GRAPH
    COOK_TEX --> GRAPH
    COOK_AUD --> GRAPH
    COOK_SHD --> GRAPH
    GRAPH --> PAK

    PAK --> SIM
    PAK --> RG
    PAK --> AUD
    SIM --> PKT --> RG
    BRG <--> SIM
    BRG <--> RG
    STUDIO <--> BRG
```

---

## 2. 6대 아키텍처 핵심 불변식 (6 Core Invariants)

1. **Zero Lifetime Infection & No Global Pointers**
   - 기존 `engine_service_locator.rs` / `game_service_locator.rs`의 `static mut` 포인터와 매니저 전반의 `'a` 라이프타임 전염을 전면 폐기합니다.
   - 모든 엔티티·위젯·에셋 참조는 `Copy + Eq + Hash + Serialize + Deserialize + JsonSchema + 'static`을 만족하는 강타입 Generational Handle(`Handle<T>`, `EntityId`, `WidgetId`) 및 128-bit BLAKE3 `AssetGuid`로 통일합니다.
   - 워크스페이스 루트에서 `[workspace.lints.rust] unsafe_code = "forbid"`를 강제하며, 향후 Layer 2 Vulkan/FFI 경계 크레이트(`engine_rhi_vk` 등)에만 예외적으로 허용 범위를 최소화합니다.

2. **World-as-Value & Strict Sim/IO Split**
   - 모든 게임·월드 상태는 단일 `SimWorld` 값 안에 존재하며, Layer 0(`core_*`)와 Layer 1(`sim_world`, `kit_*`)은 **GPU·윈도우·오디오·파일시스템·OS 시계 의존성 0%**를 유지합니다.
   - `clippy.toml`에서 `std::time::Instant::now`와 `std::time::SystemTime::now`를 금지 메서드로 등록하여 결정론 오염을 정적 검사로 차단합니다.
   - `SimWorld`는 `Clone` / `snapshot()` / `restore()` / `dry_run()`을 기본 제공해 병렬 밸런스 시뮬레이션과 원클릭 롤백을 지원합니다.

3. **CPU-First Spatial Authority**
   - GPU 렌더 패스에 결합되어 있던 `CaptureHeightMap` 의존성을 해체합니다.
   - 오프라인 익스포트/쿠킹 단계에서 CPU `HeightField`(`.hfield`)와 `CollisionBVH` 사이드카를 생성하여, 헤드리스 시뮬레이션에서도 이동·점프·시선·네비게이션이 100% 동일하게 작동합니다.

4. **Unified Command/Query Bus & Code-First Schema**
   - 인게임 콘솔, 에디터 UI, 자동화 테스트, AI MCP 에이전트가 동일한 `EngineCommand` / `EngineQuery` / `Diagnostic` / `RenderFramePacket` 타입을 공유합니다.
   - 모든 프로토콜 타입은 `core_schema`에 배치하고 `schemars::JsonSchema`를 파생하여, `engine_cli dump-schemas`로 JSON Schema를 단일 진실 원천(Single Source of Truth)에서 자동 생성합니다.

5. **Declarative RenderGraph & Slang Reflection-Driven Shaders**
   - Vulkan 1.3(`DynamicRendering`, `Synchronization2`, Bindless Descriptor Indexing)과 **Slang(`*.slang` → `slangc` → SPIR-V + `spirq` 리플렉션)**을 채택합니다.
   - 수동 배리어, 수동 5개 패스 `SPEC_RENDER_OPTION` 마스크 동기화, PushConstant `128B` 초과 및 `mat3` 16B 정렬 불일치를 빌드/쿠킹 단계에서 원천 차단합니다.

6. **Small-File (`≤ 600 LOC`) & Strict Unidirectional 4-Layer DAG**
   - AI 컨텍스트 효율과 증분 빌드 속도를 위해 **단일 Rust 소스 파일 ≤ 600줄**을 원칙으로 합니다.
   - 의존성은 `Layer 0 → Layer 1 → Layer 2 → Layer 3` 단방향 DAG만 허용합니다.

---

## 3. 확정 아키텍처 의사결정 기록 (ADR-001 ~ ADR-005)

| ID | 주제 | 결정 사항 | 근거 및 영향 |
| :--- | :--- | :--- | :--- |
| **ADR-001** | 레포지토리 분리 & 픽스처 마운트 | 독립 Git 레포 `/mnt/Workspace/ubuntunux-engine`에서 개발하고, `/mnt/Workspace/StoneAge/resources`는 **읽기 전용 입력 픽스처**로만 참조 | `StoneAge` 프로덕션 안정성을 전혀 훼손하지 않으면서 실전 3D 에셋을 첫날부터 회귀/교차 검증에 활용 |
| **ADR-002** | 셰이더 프론트엔드 | **Slang-first** (`*.slang` → `slangc` → SPIR-V + `spirq` 리플렉션) | 모듈·제네릭·파라미터 블록·리플렉션 지원으로 장기 AI 생산성과 유지보수성 극대화. `Phase 0-B` 진입 시 `slangc` 버전 고정 및 설치 스크립트/가이드 추가 |
| **ADR-003** | 오디오 런타임 백엔드 | **순수 Rust 오디오 스택(`kira` / `cpal` 3D 믹서)** 채택 (외부 `SDL2_mixer` DLL 제거) | 크로스 플랫폼/헤드리스 빌드 단순화, 선언적 버스 라우팅 및 DSP 분석(`LUFS`/`TruePeak`/3대역 스펙트럼/루프 클릭 검출)과의 일관성 확보 |
| **ADR-004** | `SimWorld` 스토리지 기반 | **`hecs` (`0.11`) + `slotmap` (`1.1`) + `ComponentRegistry`** 래핑 구조 | 자체 아키타입 스토리지 개발 비용을 줄이면서도, `EntityTable`(정규화된 오름차순 슬롯 순회)과 `BTreeMap` 기반 `ComponentRegistry`로 `Clone`, `dry_run`, 원클릭 롤백, 바이트 단위 동일 `BLAKE3` 상태 해시를 보장 |
| **ADR-005** | 구현 및 협업 프로세스 | **AI 주도 구현·자동 검증 + 마일스톤 아키텍처 브리핑 & 리뷰** | 보일러플레이트/배관/테스트 작성 속도를 극대화하되, 매 단계 완료 시 핵심 계약·불변식·검증 결과를 브리핑하여 사용자의 아키텍처 장악력을 유지 |

---

## 4. 4계층 Cargo Workspace 토폴로지 & 기존 코드베이스 이식 매핑

### 4.1 전체 크레이트 구조 (목표 토폴로지)

```text
ubuntunux-engine/
├── Cargo.toml
├── clippy.toml
├── rustfmt.toml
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
│   │   ├── kit_spatial         # [예정] CPU HeightField, Static/Dynamic BVH, Collision, Raycast
│   │   ├── kit_navigation      # [예정] NavGrid, dirty-rect NavBaker, A* + LOS, NavAgent, 고립 구역 진단
│   │   ├── kit_motor           # [예정] 3D 캐릭터 지상/경사/점프/수영 모터 & 카메라 리그 수학
│   │   ├── kit_agent_ai        # [예정] UtilityBrain, Perception, Gaze, NpcMind, Neural, StoryletDirector
│   │   ├── kit_scenario        # [예정] Timeline, Track, 컷신/액터 ControlMode 격리
│   │   ├── kit_coop            # [예정] 다자간 동기화 액션 슬롯 & 포즈 핸드오버 상태 머신
│   │   └── kit_ui_core         # [예정] SlotMap 위젯 트리, 2-Pass 레이아웃, 포커스, 로컬라이제이션
│   │
│   ├── [Layer 2: Engine Runtime Shell & RHI]
│   │   ├── engine_rhi          # [예정] 그래픽스 추상화 경계 (Vulkan 1.3 기본, DX12/AGC 확장점)
│   │   ├── engine_rhi_vk       # [예정] DynamicRendering, Sync2, Bindless, Offscreen/Swapchain, GpuProfiler
│   │   ├── engine_render       # [예정] 선언적 RenderGraph + Atmosphere, Ocean, Shadow, Landscape, Grass, FX, Font
│   │   ├── engine_audio        # [예정] 순수 Rust(kira/cpal) 3D 공간 오디오, 버스 라우팅, Bank 런타임
│   │   ├── engine_platform     # [예정] winit 윈도우, 멀티 게임패드 InputMapper, 비동기 Asset Streamer
│   │   └── engine_bridge       # [예정] 런타임 MCP / JSON-RPC / WebSocket 서버 (명령·쿼리·캡처·핫리로드)
│   │
│   └── [Layer 3: MCP Resource Factory, CLI & Game]
│       ├── pipeline_asset_db   # [예정] BLAKE3 asset_manifest.json, 태그 카탈로그, 역참조 DAG(--impact), 예산 감사
│       ├── pipeline_cook_3d    # [예정] glTF 검증, 메쉬 최적화, 65-bone 리그 검증, CPU HeightField 베이킹
│       ├── pipeline_cook_tex   # [예정] PBR 물리 범위 검사, ORM 채널 패킹, BCn DDS 쿠킹
│       ├── pipeline_cook_audio # [예정] LUFS/TruePeak/스펙트럼/루프 Zero-Crossing 분석 & Ogg/Opus/Bank 쿠킹
│       ├── pipeline_cook_shd   # [예정] Slang(slangc) 컴파일, SPIR-V 리플렉션, 바인딩/PushConstant 검증
│       ├── engine_cli          # [Phase 0-A 구현] dump-schemas / headless-sim / inspect-fixtures (+ 향후 offscreen-shot, mcp-asset)
│       ├── game_next_domain    # [예정] 차기작 고유 데이터·아이템·경제·유틸리티 액션 (Headless 가능)
│       └── game_next_app       # [예정] 실행 진입점 (--mode interactive | headless-sim | offscreen-shot)
│
├── shaders/                    # [예정: Phase 0-B] Slang 모듈(*.slang) 루트
├── blender_addon_v2/           # [예정: Phase 4] 결정론적 고수준 오퍼레이터 중심 Blender 5.3 애드온
└── studio_web/                 # [예정: Phase 6] TypeScript 감각 튜닝 마이크로 UI (슬라이더·커브·A/B Evals)
```

### 4.2 현행 코드베이스(`RustEngine3D` + `StoneAge`) 이식 판정 매트릭스

| 도메인 | 현행 소스 위치 | 판정 | 이식 목적지 및 변경 핵심 |
| :--- | :--- | :---: | :--- |
| **수학 / 충돌 / 높이맵** | `RustEngine3D/src/utilities/math.rs`, `collision.rs`, `height_map.rs` | **이식** | `core_math`(완료), `kit_spatial` (GPU 캡처 제거, CPU `.hfield` 데이터화) |
| **네비게이션 전체** | `StoneAge/src/game_module/navigation/*` | **이식** | `kit_navigation` (전역 호출 제거, `HeightField` 트레이트 주입) |
| **자율 AI / 기억 / 스토리렛** | `utility_brain/*`, `npc_mind/*`, `neural/*`, `storylet_director/*` | **분리 이식** | `kit_agent_ai` (범용 스코어러/메모리 코어만 추출, 게임 전용 액션 분리) |
| **시나리오 / 협동 액션** | `scenario_timeline.rs`, `scenario_director.rs`, `coop_actions/*` | **분리 이식** | `kit_scenario`, `kit_coop` (`ControlMode` 및 페어링 상태 머신 일반화) |
| **캐릭터 모터 / 입력 / 옵션** | `controller.rs`, `game_input.rs`, `game_option.rs` | **이식** | `kit_motor`, `engine_platform` |
| **환경 & 특수 렌더 패스** | `precomputed_atmosphere.rs`, `fft_ocean.rs`, `StoneAge/src/render_pass/*` | **승격 이식** | `engine_render` (Slang 셰이더 + 선언적 RenderGraph 노드로 통합) |
| **애니메이션 / 폰트 / 쿠커** | `animation.rs`, `dynamic_font_atlas.rs`, `texture_cooker.rs` | **이식** | `engine_render`, `pipeline_cook_3d`, `pipeline_cook_tex` |
| **UI 레이아웃 & 위젯** | `RustEngine3D/src/scene/ui/*`, `StoneAge/src/game_module/widgets/*` | **재설계** | `kit_ui_core` (2-Pass 레이아웃 유지, `*mut` 포인터를 `SlotMap`으로 교체) |
| **Vulkan 컨텍스트** | `RustEngine3D/src/vulkan_context/*` | **재설계** | `engine_rhi_vk` (`GpuProfiler` 핵심만 계승, Vulkan 1.3 + Bindless 슬림화) |
| **오디오 런타임** | `RustEngine3D/src/audio/audio_manager.rs` (`SDL2_mixer`) | **재설계** | `engine_audio` (순수 Rust `kira`/`cpal` 3D 믹서 + 타입 안전 `.bank`) |
| **전역 로케이터 / 거대 매니저** | `engine_service_locator.rs`, `game_service_locator.rs`, `engine_core.rs`, `scene_manager.rs`, `collada_loader.rs` | **폐기** | `SimWorld` + `RenderFramePacket` + `Handle<T>` 구조로 완전 대체 |

---

## 5. 핵심 데이터 경계 규격

### 5.1 강타입 Generational Handle & BLAKE3 AssetGuid (`core_ids`)

- `Handle<T>`는 `PhantomData<fn() -> T>`를 사용해 `T`가 `Clone`/`Debug`/`Serialize`를 구현하지 않더라도 항상 `Copy + Eq + Ord + Hash + Serialize + Deserialize + JsonSchema`를 만족합니다.
- `HandleAllocator<T>`는 min-index 우선(`BinaryHeap<Reverse<u32>>`) 프리 리스트를 사용해 슬롯 재사용 순서가 항상 결정론적입니다.
- `AssetGuid`는 논리 경로(`\` → `/`, 선행 `./`·`/` 제거) 또는 파일 바이트의 `BLAKE3` 해시 상위 16바이트(128-bit)이며, JSON/MCP/Web 경계에서 JS IEEE-754 정밀도 손실을 피하기 위해 **32자리 소문자 16진수 문자열**로 직렬화합니다.

```rust
pub struct Handle<T> {
    pub index: u32,
    pub generation: u32,
    _marker: std::marker::PhantomData<fn() -> T>,
}

pub struct AssetGuid([u8; 16]); // JSON: "^[0-9a-f]{32}$"
```

### 5.2 좌표계 규약 (`core_math`)

- **월드/뷰 공간:** Left-Handed Y-Up (`+X` Right, `+Y` Up, `+Z` Forward), Front-Face `CLOCKWISE`.
- **오일러 회전 순서:** Intrinsic **Y-Z-X** (`R = R_y(yaw) * R_z(roll) * R_x(pitch)`), `RustEngine3D` 및 Blender 익스포트 변환과 100% 일치. 분해 시 스케일을 먼저 정규화하여 비균일 스케일 왜곡을 제거합니다.
- **Vulkan 클립 공간:** Y-Flipped + **Reversed-Z** (`near → 1.0`, `far → 0.0`).
- **glTF RH → LH 변환:**
  - 정적 정점/노드 행렬: `F * M` (`F = diag(1, 1, -1, 1)`, row 2 부호 반전)
  - 스켈레톤/본 TRS: `F * M * F` 유사 변환 (`t.z = -t.z`, `q = (w, -x, -y, +z)`)으로 `det > 0` 유지.
- **AABB 변환:** Arvo 방식 (`center' = M * center`, `extents' = |M_{3x3}| * extents`).

### 5.3 프로토콜 및 프레임 추출 경계 (`core_schema`)

`RenderFramePacket`을 `engine_render`가 아닌 `core_schema`(Layer 0)에 배치함으로써, `sim_world`(Layer 1)가 상위 렌더링 크레이트에 의존하지 않고 불변 프레임 패킷을 직접 생산합니다.

- `EngineCommand`: `LoadScene`, `SpawnActor`, `DespawnActor`, `SetTransform`, `PatchComponent`, `SetTuningParam`, `HotReloadAsset`, `StepSimulation`, `ResetSimulation`
- `EngineQuery`: `WorldSummary`, `ListEntities`, `InspectEntity`, `GetTuningParams`, `CaptureFramePacket`
- `Diagnostic`: `{ code, severity, target_path, message, metrics, fix_hint }`
- `RenderFramePacket`: `{ tick, alpha, camera, environment, opaque_draws, transparent_draws, skin_matrices, ui_primitives, debug_primitives }`

### 5.4 결정론적 `SimWorld` 내부 구조 (`sim_world`)

- `EntityTable`: `slotmap::SlotMap<SlotKey, EntitySlot>`와 `EntityId ↔ hecs::Entity` 양방향 매핑 + min-index 프리 리스트를 결합해, `Clone`/스냅샷 복원 후에도 동일한 `EntityId`(index, generation)와 다음 할당 순서를 유지합니다.
- `ComponentRegistry`: `BTreeMap<String, RegisteredComponentOps>`로 컴포넌트를 등록하여 `Clone`, JSON 조회(`InspectEntity`), 부분 JSON 패치(`PatchComponent`), `BLAKE3` 상태 해시 순서를 항상 고정합니다.
- **`-0.0` 정규화:** IEEE-754 `-0.0`과 `+0.0`은 JSON 문자열(`"-0.0"` vs `"0.0"`)이 달라 해시 불일치를 유발할 수 있으므로, 해싱 시 정규화된 캐노니컬 JSON 직렬화를 통해 `-0.0`을 `0.0`으로 통일합니다.

---

## 6. Slang 셰이더 파이프라인 규격 (Phase 0-B 대비)

`ADR-002`에 따라 모든 신규 셰이더는 **Slang**으로 작성합니다.

- **디렉터리 구조:** `shaders/` 아래 공통 모듈(`common/math.slang`, `common/camera.slang`, `common/pbr.slang`)과 패스별 엔트리(`passes/*.slang`)로 분리합니다.
- **컴파일 흐름:** `*.slang` → `slangc -target spirv -profile spirv_1_5 -matrix-layout-column-major` → `.spirv` → `spirq` 리플렉션 검증.
- **빌드/쿠킹 불변식:**
  - Push Constant 블록 크기 `≤ 128 bytes` 자동 검사
  - `mat3` 등 16B 정렬 경계 위반 자동 검사
  - 디스크립터 바인딩 테이블 JSON 자동 추출 → Rust 파이프라인 레이아웃 생성 및 일치 검증
- **개발 환경 준비 (`Phase 0-B` 첫 작업):**
  - 현재 시스템 Vulkan SDK(`1.3.290.0`)에는 `glslangValidator`/`dxc`만 설치되어 있고 `slangc`는 미설치 상태입니다.
  - `Phase 0-B` 착수 시 공식 Slang 릴리스 바이너리를 고정 버전으로 설치하고 `scripts/install_slang.sh` 또는 환경 변수(`SLANGC`) 체크를 `pipeline_cook_shd`에 포함합니다.
