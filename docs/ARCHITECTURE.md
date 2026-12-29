# ubuntunux-engine 아키텍처 설계서 (v2.5)

본 문서는 `ubuntunux-engine`의 핵심 설계 원칙, 확정된 아키텍처 의사결정(**ADR-001 ~ ADR-014**), **엔진 9개 도메인 크레이트 + 차기작 `game_next` 4계층 토폴로지**, **리소스 제작 3원화 & 웹 브라우저 데이터 시각화(`Data Atlas`)**, **Vulkan 1.3 `Hybrid G-Buffer Deferred + GPU-Driven Indirect + Bindless` 렌더링 파이프라인**, **런타임 플러그인/전략 핫스왑**, **3계층 스트리밍 캐시 · 4-Lane 로딩 · 무튀김(Zero-Pop) LOD**, **`StoneAge` 범용 AI/전술 프레임워크**, **AI 자가 플레이 · 감각/재미 텔레메트리 · 시간 여행 디버깅(`ADR-011`)**, **에셋 레이어 오버레이(`ADR-012`)**, **폐루프 프로시저럴 오디오 파이프라인(`ADR-013`)**, **범용 프레임워크 분리 & 프로덕션 런타임 파이프라인(`ADR-014`)**을 정의합니다.

> **핵심 설계 대원칙: 이중 닫힌 루프 (Dual Closed-Loop)**
> AI 에이전트가 코드와 에셋을 감으로 통째로 생성하지 않고, **① 리소스 제작·쿠킹·시각화 루프(`engine_cli mcp-asset` + `Data Atlas`)**와 **② 결정론적 시뮬레이션·렌더링 실행 루프(`engine_runtime::bridge` + Zero-Step Auto-Cook Watcher)** 양쪽 모두에서 **정량 검증 수치(JSON) + 시각/청각 지표 + Dry-run/롤백 안전장치**를 즉시 돌려받도록 설계합니다.

---

## 0. 업스트림 기준선 & 이식 전 재분석 프로토콜

`https://github.com/ubuntunux/RustEngine3D` 및 `https://github.com/ubuntunux/StoneAge`는 계속 진화하므로, 모든 기능 이식 작업은 착수 전 [`AGENTS.md`](../AGENTS.md)의 **Pre-Port Upstream Re-Audit**를 수행하여 본 문서와 [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md)를 최신 코드 기준으로 동기화합니다.

| 업스트림 저장소 | 감사 일자 | 기준선 커밋 SHA (로컬/원격 일치) | Rust 소스 규모 |
| :--- | :---: | :--- | :---: |
| `RustEngine3D` | `2026-12-28` | `33629d9` (`33629d9c06af09763d7e525ba375a3b62f669b32`) | `67,081 LOC` (`src/`) |
| `StoneAge` | `2026-12-28` | `d2b7a9ab` (`d2b7a9abd659ca384889d5dbe1626f1ff50e2600`, `510c9432` 이후 오디오/모달/크리틱 고도화) | `175,566 LOC` (`src/`) |

**프로덕션 전환 재감사 메모 (`2026-12-28`, Phase 0~6 기반 vs Phase 7~10 런타임 완성):**
- Phase 0~6에서 결정론 커널(`core_*`, `sim_world`), VFS/UBPK/레이어 오버레이(`ADR-012`), 텍스처/오디오/셰이더 쿠커(`ADR-013`), `Data Atlas`/`studio_web`, `deploy.py` 및 트레이서 불릿 오프스크린 렌더러를 구축 완료했습니다.
- 다만 Phase 3~5의 일부 렌더링/애니메이션/물리/오디오/디바이스 항목은 **선언형 토폴로지·CPU 수학 유틸·CLI 스모크 스캐폴드** 상태입니다. 또한 초기 문서의 `Clustered Forward+` 단독안은 화면 공간 GI(`GTAO`/`SSR`/`SSGI`), 디퍼드 데칼, 다수 동적 광원 측면에서 `RustEngine3D`의 검증된 G-Buffer 자산과 충돌하므로 **`Hybrid G-Buffer Deferred (4-MRT + Reversed-Z + Camera-Relative) + Hi-Z GPU-Driven Indirect Draw + Bindless + Forward Translucent`**으로 공식 개정합니다.
- Phase 7~10에서는 **특정 게임 로직(라이프심·종족 하드코딩·고유 전투 공식)을 철저히 배제한 엔진 및 범용 `sim_kits` 프레임워크**만 이식·현대화하고, Blender 분리형 공유 애니메이션 익스포터 및 `.scene`/`.model` 런타임 로더를 완성하여 즉시 본편 게임 제작에 돌입할 수 있는 상태를 달성합니다.

**리소스 레이어 서브시스템 재감사 메모 (`2026-12-27`):**
- `StoneAge`/`RustEngine3D`는 개발·deploy 시 `RustEngine3D/engine_resources`를 `resources/engine_resources`(410개 파일 git 추적)로 `mtime` 기준 복사하고 `resources.txt` 기반 게임 우선 오버라이드, 엔진→게임 텍스처 쿠킹, `HashMap` 기반 셰이더 컴파일을 수행함을 확인.
- `ubuntunux-engine`은 파일 복사·`mtime`·런타임 쿠킹·비결정 순회 부작용을 제거하기 위해 **`asset_layer.json` 기반 무복사 오버레이 마운트 & 레이어 고정 Blender 익스포트(`ADR-012`)**로 재설계.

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
        D2["Domain 2: Schema Text & 2D\ngame_data / .matinst / .bank / l10n / 2D Sprite·Tile"]
        D3["Domain 3: Declarative UI\nSlotMap 2-Pass Code/Data + Python PNG Scripts"]
        SHD["Shaders\nNew *.slang + Legacy Compute/PostFX *.glsl"]
        SCMCP["supercollider-mcp (.scd NRT Synthesis)"]
        IMGGEN["Image / PBR Texture Generator"]
    end

    subgraph Factory["Layer 3: engine_pipeline & Web Data Atlas"]
        WATCH["Zero-Step Auto-Cook Watcher (BLAKE3, 0.1-0.3s)"]
        GRAPH["asset_db: Manifest, Tag Catalog & Reverse DAG (--impact)"]
        COOK_3D["cook_3d: mesh.ingest_raw / 65-bone / .hfield"]
        COOK_TEX["cook_tex: PBR Audit / ORM Pack / BCn DDS"]
        COOK_AUD["cook_audio: Hybrid Foley + .scd NRT / LUFS & Loop Analyzer"]
        COOK_SHD["cook_shd: Slang (slangc) + Compute/PostFX GLSL -> SPIR-V + spirq"]
        ATLAS["Data Atlas (tools/visualize_data.py / engine_cli atlas)\nStatic HTML or Local Web Browser Viewer"]
    end

    subgraph Runtime["9-Crate Engine Workspace + game_next (Native-First)"]
        SIM["Layer 1: Hybrid SimWorld & sim_kits\n(ECS + Typed Resources + FlightRecorder + Persona Bots)"]
        PKT["RenderFramePacket (2-Frame Ring, CPU Camera-Relative)"]
        REND["Layer 2: engine_render\n(Vulkan 1.3, Hi-Z Indirect + Bindless G-Buffer Deferred, GTAO/SSR/SSGI, Filmstrip/AOV/2D BBox)"]
        RT["Layer 2: engine_runtime\n(winit, Async VFS/rustls, kira/cpal, QUIC Net Adapter, Bridge)"]
        STUDIO["studio_web (Phase 6: Live WebSocket Sliders & A/B Evals)"]
    end

    AI <--> D1
    AI <--> D2
    AI <--> D3
    AI <--> SHD
    AI <--> SCMCP
    AI <--> IMGGEN

    D1 --> COOK_3D
    D1 -. "Blender Live-Link" .-> RT
    D2 --> WATCH
    D3 -. "UI PNGs" .-> COOK_TEX
    D3 -. "UI Layout Data" .-> WATCH
    SHD --> WATCH
    WATCH -. "shader edits" .-> COOK_SHD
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

5. **Declarative RenderGraph & Universal SPIR-V Reflection (Slang-First Surface + Legacy Compute/PostFX GLSL)**
   - `engine_render`는 오직 **SPIR-V 바이너리와 `spirq` 리플렉션 메타데이터**만 소비하며, Vulkan 1.3(`DynamicRendering`, `Synchronization2`, `GPU-Driven Indirect Draw`, 전역 `Set 0 Bindless`) 기반 **`Hybrid G-Buffer Deferred + Forward Translucent`**으로 동작합니다.
   - **G-Buffer/반투명 월드 서피스 셰이더(Static/Skinned, Landscape, Grass, Face, FX 등) 및 모든 신규 셰이더는 Slang(`*.slang` → `slangc`)**으로 작성하여 4-MRT G-Buffer · `Camera-Relative` · `Bindless` 공통 규약을 만족시킵니다. (레거시 `VkRenderPass`/`VkFramebuffer` 껍데기는 폐기하고 BRDF/트라이플래너/오버레이 수식만 이식)
   - **패스 독립형 Compute / 라이팅 / LUT / Post-FX GLSL(`Hi-Z Cull`, `GTAO`, `SSR`, `SSGI`, `Deferred Composite`, `Precomputed Atmosphere` LUT, `FFT Ocean`, `Froxel Fog`, `Bloom`, `TAA`, `16-bit Pixel Art`, `ToneMapping`, `DoF`, `Font`)은 `glslangValidator` → SPIR-V로 병행 흡수**합니다.
   - `spirq`가 PushConstant `128B` 초과, `mat3` 16B 정렬 불일치, 바인딩 불일치를 쿠킹 시점에 원천 차단합니다.

6. **Small-File (`≤ 600 LOC`) & Cohesive 9-Crate (+ `game_next`) 4-Layer DAG**
   - AI 컨텍스트 효율과 증분 빌드 속도를 위해 **단일 Rust 소스 파일 ≤ 600줄**을 유지합니다.
   - 단, Rust의 Orphan Rule 래퍼 폭증과 크레이트 간 배선 마찰을 막기 위해 과분할(25개)을 피하고 **엔진 9개 도메인 크레이트 + 차기작 `game_next` 크레이트(`Layer 0 → Layer 1 → Layer 2 → Layer 3` 단방향 DAG)**로 응집성 있게 구성합니다.

---

## 3. 확정 아키텍처 의사결정 기록 (ADR-001 ~ ADR-014)

| ID | 주제 | 결정 사항 | 근거 및 영향 |
| :--- | :--- | :--- | :--- |
| **ADR-001** | 레포지토리 분리 & 픽스처 마운트 | 독립 Git 레포 `/mnt/Workspace/ubuntunux-engine`에서 개발하고, `/mnt/Workspace/StoneAge/resources`는 **읽기 전용 입력 픽스처**로만 참조 | `StoneAge` 프로덕션 안정성을 전혀 훼손하지 않으면서 실전 3D/오디오/셰이더 에셋을 첫날부터 회귀/교차 검증에 활용 |
| **ADR-002** | 셰이더 프론트엔드 (v2.4 개정) | **SPIR-V 단일 백엔드 + Slang-First(G-Buffer/반투명 서피스 및 신규, `slangc`) · Compute/라이팅/LUT/PostFX GLSL(`glslangValidator`) 병행 인제스트** + 공통 `spirq` 리플렉션 검증 | `Hybrid G-Buffer Deferred + Bindless` 서피스 규약을 Slang으로 통일하면서도 `RustEngine3D`의 검증된 라이팅·`GTAO`/`SSR`/`SSGI`·대기·바다·후처리 GLSL 수식을 재작성 지연 없이 즉시 흡수 |
| **ADR-003** | 오디오 런타임 & 파이프라인 | **순수 Rust 오디오 스택(`cpal` 출력 + 락프리 SPSC 링 + `vorbis_rs` 3D 믹서)** + **하이브리드 레이어 `.bank`(실음원 Foley + SuperCollider `.scd` NRT 합성)** | 외부 `SDL2_mixer` DLL 제거, 크로스 플랫폼/헤드리스 단순화, 순수 합성음의 이질감을 실음원 트랜지언트 레이어로 보완 |
| **ADR-004** | `SimWorld` 스토리지 기반 | **`hecs` (`0.11`) + `slotmap` (`1.1`) + `ComponentRegistry`** 래핑 구조 | `EntityTable`(정규화된 오름차순 슬롯 순회)과 `BTreeMap` 기반 `ComponentRegistry`로 `Clone`, `dry_run`, 원클릭 롤백, 바이트 단위 동일 `BLAKE3` 상태 해시 보장 |
| **ADR-005** | 구현 및 협업 프로세스 | **AI 주도 구현·자동 검증 + 마일스톤 아키텍처 브리핑 & 리뷰** | 보일러플레이트/배관/테스트 작성 속도를 극대화하되, 매 단계 완료 시 핵심 계약·불변식·검증 결과를 브리핑하여 사용자의 아키텍처 장악력 유지 |
| **ADR-006** | 리소스 제작 3원화 & 9-크레이트 통합 | **① Blender(`mesh`/`model`/`effect(fx)`/`game_scene`/`scenario`) · ② 스키마 텍스트 + 웹 브라우저 데이터 시각화(`Data Atlas`) · ③ 선언형 UI(`SlotMap` + Python 텍스처 스크립트)** 및 **9-크레이트 도메인 통합** | 3D·공간·타임라인은 Blender 시각 뷰포트에서 작업하고, 비공간 `game_data`/메타데이터는 Blender 없이 초고속 텍스트 편집 + 웹 시각화(`Data Atlas`)로 처리하여 개인 개발 이터레이션·퀄리티·AI 효율 극대화 |
| **ADR-007** | 네이티브 우선 & 보안 스트리밍/업로드/멀티플레이 | **네이티브 Vulkan 1.3 (`ash`) 유지** + **`VirtualAssetIo`(`rustls` TLS 1.3 + `ed25519` 서명 매니페스트 + `BLAKE3` 청크 검증 + Data-Only 안전 디코더)** + **3rd-Party `quinn` QUIC/멀티플레이 경계(`(Tick, PlayerId, InputFrame)`)** | 브라우저(`WebGPU`/`wasm32`) 제약(캐시 용량·Bindless/RayQuery 손실·CORS/WebRTC TURN) 없이 더 강력한 보안과 런타임 다운로드·업로드·스트리밍 즉시 플레이·소규모 멀티플레이 달성 |
| **ADR-008** | `Hybrid SimWorld` · 멀티스레딩 · `Hybrid G-Buffer Deferred` 렌더 · 다장르 (v2.4 개정) | **Hybrid SimWorld(`hecs` + `Typed Resources` + `SlotMap` + Sim/Cosmetic 분리)**, **3단 결정론 멀티스레딩(2-Frame Ring + `rayon` Gather-Apply + Dedicated Transfer Queue)**, **`Hi-Z GPU-Driven Indirect Draw + Bindless + 4-MRT G-Buffer Deferred (Reversed-Z, Camera-Relative) + Deferred Decal + Screen-Space GTAO/SSR/SSGI + Froxel Volumetrics + Forward Translucent`** (+ 선택형 `VK_KHR_ray_query`/`3DGS`), **3계층 범용 NPC AI**, **5장르(`RPG/FPS/RTS/2D/Flight`) 공통 규약** | `GTAO`/`SSR`/`SSGI`/`TAA`/디퍼드 데칼/다수 동적 광원에서 중복 지오메트리·오버드로우와 셰이더 VGPR 폭증을 없애고, UE5급 현대적 G-Buffer 디퍼드 위에 Indirect/Bindless·`Camera-Relative`·2D/반투명 예외 경로를 깔끔히 결합 |
| **ADR-009** | 확장성 & 런타임 동적 재구성 | **고정 페이즈 `SimPlugin`/`SimSchedule` + `BehaviorRegistry` 전략 핫스왑 + `RenderFeature` 선언형 그래프 노드 + 세대 캐시형 `TuningParam<T>`** (`dlopen` `.dll`/`.so` 핫로드 미채택) | Rust ABI 불안정·`TypeId` 붕괴·`unsafe` 위반·Data-Only 보안 침해 없이 런타임 시스템 ON/OFF, 이동/카메라/AI 전략 교체, 패스 재컴파일, 파라미터·SPIR-V 즉시 핫리로드 달성 |
| **ADR-010** | 스트리밍 캐시 · 로딩 · 무튀김 LOD | **3계층 스트리밍 캐시(`L3 Disk CAS` ↔ `L2 RAM Epoch Queue` ↔ `L1 gpu-allocator VRAM + Mip-Tail-First DDS`) + 4-Lane 로딩 스레드 + 무튀김 LOD(`SSE ±10%` 히스테리시스 + `STBN` 디더 크로스페이드 + `CDLOD` 모핑 + `meshopt` `LOD0..3`/`HLOD`/Octahedral Impostor)** | 다운로드 스트리밍 기반 오픈월드에서 프레임 드랍(`0ms`), 대역폭/OOM 폭주, 지형 낙하, LOD 팝핑·경계 깜빡임 원천 차단 |
| **ADR-011** | AI 자가 플레이 · 감각/재미 검증 · 시간 여행 디버깅 | **Black-Box `FlightRecorder` + `replay-debug` 1틱 시간 여행 Diff + `TemporalFilmstrip`(`3×4` 연속 타일 PNG & 2D `EntityId` BBox JSON) + `Game-Feel Telemetry`(`ImpactSync ±16~33ms`, `foot_skate`) + `PersonaPlaytestBot`(`Action Entropy`, `Tension Wave`, 불합리함 검출)** | 정적 검증과 단일 스크린샷의 한계를 넘어 멀티모달 AI가 타이밍·손맛·페이싱·복잡 버그의 인과관계를 스스로 판독·디버깅·튜닝하도록 Phase 0-B~2부터 조기 내장 |
| **ADR-012** | 에셋 레이어 오버레이 & 레이어 고정 Blender 익스포트 | **`asset_layer.json` 선언 기반 무복사 오버레이 스택(`game → engine` DFS 우선순위) + `allowed_overrides` 허용 목록 + 배포 시점 `PakBuilder::build_from_vfs` 병합 + `blender_addon_v2/asset_layer.py` 소유 레이어 내부 익스포트 격리** | `StoneAge`식 `engine_resources` 파일 복사·git 중복 추적·`mtime` 왜곡·런타임 쿠킹을 제거하고, 엔진/게임이 각자 `assets_src/`와 `assets/`를 독립 관리·익스포트하며 충돌 없이 합성 |
| **ADR-013** | 폐루프 프로시저럴 오디오 파이프라인 | **`Stage 0(supercollider-mcp 오디션) → Stage 1(SC NRT: SC_OUT_WAV/SC_PARAMS_JSON) → Stage 2(Python Acoustic Critic) → Stage 3(.scd 전용 수정) → Stage 4a(Python 레벨 보존 polish_audio) → Rust cook-audio(믹싱/LUFS/OGG/.bank) → Stage 4b(사후 코덱 감사) → 레이어 원자적 커밋`** | 음색/공명 결함(metallic ringing 등)을 후처리로 감추지 않고 `.scd` 단일 진실 원천에서 근본 수정하며, `supercollider-mcp`는 프로토타이핑 전용으로 격리하고 최종 LUFS/OGG/.bank 생성은 결정론적 Rust 쿠커가 담당 |
| **ADR-014** | 범용 프레임워크 분리 & 프로덕션 런타임 파이프라인 | **3계층 엄격 분리(엔진 코어 / 장르 불변 `sim_kits` / 호스트 게임 도메인 — `StoneAge` 라이프심/종족 하드코딩 배제)**, **Layer 1 고정 틱 결정론 스켈레탈 애니메이션(`sim_kits::anim`)**, **분리형 공유/리타게팅 `.gltf` 애니메이션 클립(+단일 파일 내장 겸용) & Blender 계층 추출(`blender_addon_v2`)**, **`.scene`/`.model`/`.matinst`/`.fx`/`.scenario` 런타임 로더** | 특정 게임(`StoneAge`/`GoldenHammer`) 규칙이 엔진을 오염시키지 않게 하고, 코드 하드코딩 없이 Blender/SC/텍스트 에셋만으로 즉시 게임 제작에 돌입 가능한 재사용 프레임워크 확립 |

---

## 4. 4계층 9-크레이트 Cargo Workspace 토폴로지 & 이식 매핑

### 4.1 전체 워크스페이스 구조 (엔진 9개 도메인 크레이트 + 차기작 `game_next`)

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
│   │   └── core_schema         # [Phase 1-A 구현] EngineCommand, EngineQuery, Diagnostic, Tuning, RenderFramePacket, VirtualAssetIo/InMemoryAssetIo, Telemetry/FlightRecorder, AssetManifest/SignedAssetManifest/DataOnlyLimits 스키마
│   │
│   ├── [Layer 1: Pure Sim & Gameplay Kits — GPU/Window/Audio/IO 의존성 0%]
│   │   ├── sim_world           # [Phase 2 구현 완료] Hybrid SimWorld, 8페이즈 SimPlugin/SimSchedule, BehaviorRegistry, 세대 캐시형 TuningParam<T>, TypedResources, RelationTable, InputBuffer, CosmeticWorld, rayon parallel_gather_apply, FlightRecorder & ReplayBundle/replay_and_diff
│   │   └── sim_kits            # [Phase 2 구현 완료] 내부 모듈로 응집:
│   │       ├── spatial         #   CPU HeightField(Hole Mask + LOD0 bilinear), CollisionBvh, ChunkCoord, WorldCellStreamer(예측 원뿔 + 물리 바닥 안전 락)
│   │       ├── physics         #   rapier3d 0.36 브릿지: LH↔RH 경계, HeightField 콜라이더, 속도 게이트 CCD, 더블버퍼 래그돌, 본-캡슐 히트박스 리와인드
│   │       ├── navigation      #   NavGrid, dirty-rect NavBaker, A*, NAV_ISLAND_DETECTED, RTS FlowField/boids_separation
│   │       ├── motor           #   PlayerController, 6-DoF 쿼터니언 회전/비행, 코요테/선입력/전략 핫스왑, 스프링 암 카메라(_camera_collision)
│   │       ├── agent_ai        #   StoneAge @ 86d8e2d7 진화형 NPC AI 6대 서브시스템(dna, synapse/LTP, self_monitor, volition, utility+play_pattern+wardrobe, mind+storylet+somatic) + FastNpcAgent 병렬 배치
│   │       ├── scenario_coop   #   ScenarioTimeline, ControlMode 격리, CoopActionSlot 핸드오버
│   │       ├── playtest_eval   #   PersonaPlaytestBot(4종), LocomotionFeelReport, ImpactSyncReport, FunProxyReport
│   │       └── ui_core         #   [Phase 5 구현 완료] SlotMap 2-Pass 위젯 트리, 둥근 부모 영역 마스크 보존, 9-Slice, 게임패드/마우스 포커스, query_ui_tree DTO
│   │
│   ├── [Layer 2: Engine Render & Runtime Shell (Native-First)]
│   │   ├── engine_render       # [Phase 5 구현 완료] rhi / rhi_vk(Vulkan 1.3 DynamicRendering, Sync2, Dedicated Transfer Queue 프로브, L1VramPool gpu-allocator, Bindless/RayQuery 프로브, LookDevPostFxPipeline Compute, GpuProfiler, Swapchain), render_graph(11 RenderFeature), lod(SSE/STBN/CDLOD/Octahedral), skinning(65-bone/MasterPose/Sockets), sprite2d, font(swash 한글 TTF 4× 슈퍼샘플/S-커브 LUT), ssim, passes/{lighting,env_fx}, Filmstrip/AOV
│   │   └── engine_runtime      # [Phase 6 구현 완료] vfs(LocalFs, UBPK Pak, L3 CAS, TLS 1.3 CDN, L2 Epoch Queue, 4-Lane Loader), watcher(notify+BLAKE3 Auto-Cook), bridge(HotReloadBridge), live_link(TCP), studio/studio_ws(HTTP+RFC 6455 WebSocket 튜닝 서버), platform(Swapchain 복구/커서 그랩/리바인드/TwoFrameRenderRing/TransferQueueCoordinator), audio(vorbis_rs 3D 공간 오디오+.bank), net(RollbackNetAdapter/UDP 루프백/보안 업로드), watchdog(PlaytestWatchdog), clock, shutdown, runner
│   │
│   └── [Layer 3: Pipeline, CLI & Game]
│       ├── engine_pipeline     # [Phase 3+ 구현 완료] asset_db(rayon+BLAKE3, layered scan/오버라이드 검증, 역참조 DAG, Ed25519 서명, 롤백), cook_3d(.hfield/시임잠금 LOD0..3/HLOD/Octahedral Impostor), cook_tex(PBR/ORM/Mip-Tail-First BC7/BC5/BC4 DDS), cook_audio(Foley+.scd NRT/LUFS/OGG), cook_shd(13모듈 듀얼 프론트엔드 스위트 + .spv/.reflect.json 디스크 출력)
│       ├── forge_cli           # [분리 준비 완료] 0% 런타임 의존성(Rust/Haskell/Zig 공용) 독립 에셋 쿠커, MCP 8도구(shader.cook 포함), 플러그형 ingest-raw, 골든 픽스처 생성/검증기
│       ├── engine_cli          # [Phase 6+ 구현 완료] dump-schemas / headless-sim / inspect-fixtures / asset-db / asset-layers / cook-tex / cook-audio / cook-shd / mcp-asset(8도구) / atlas / capture-filmstrip / check-shaders / offscreen-shot / sim-balance / npc-soak / replay-debug / phase3-bench / ingest-raw / livelink-test / phase5-verify / studio
│       └── game_next           # [Phase 6 구현 완료] "Hearth & Ruin Frontier" 차기작 버티컬 슬라이스(domain: 경제/제작/UtilityBrain/StoryletDirector/병렬 밸런스 + app: 250fps RuntimeApp + verify-e2e)
│
├── asset_layer.json            # [ADR-012] 엔진 기본 에셋 레이어 매니페스트 (`ubuntunux-engine`, `assets` / `shaders -> ubuntunux_asset_manager/shaders`)
├── assets/                     # [ADR-012] 엔진 기본 런타임 에셋 (`assets/<domain>/engine/...`, 9개 파일)
├── assets_src/                 # [ADR-012] 엔진 레이어 저작 소스 안내 및 `.blend` 보관 규칙
├── ubuntunux_asset_manager/    # [다중 엔진 공용 서브모듈] core_{ids,math,schema}, engine_pipeline, forge_cli, spec/(27종), shaders/, blender_addon_v2/, studio_web/, tools/audio/(ADR-013), visualize_data.py, cleanup_tmp_runs.py
└── tools/
    ├── build_engine_assets_blender.py # [ADR-012] `LayerExportContext` 기반 엔진 기본 에셋 무인 빌더
    └── verify_engine.py               # 엔진 단독 검증 러너 (`run_test.sh` 진입점)
```

> **공동 개발 실전 검증 호스트 (`GoldenHammer`):** `ubuntunux-engine`은 범용 9-크레이트 토폴로지를 유지하며, 현재는 상위 저장소 `GoldenHammer`(서브모듈 마운트)가 `game_next`의 선행 Living Testbed 역할을 수행합니다. `GoldenHammer`의 **노드 기반 전략 캠페인(동시 점령 · 경로 의존적 전선 변화 · 보상 성장 vs 중요 인물 생존) + `60 Hz` 결정론적 3D 액션 전투** 루프를 통해 `Data Atlas` DAG(Phase 1), `SimWorld`/`OffMapSimState`/`sim-balance`(Phase 2), 65-bone 동적 무기 소켓(Phase 3~4), `ui_core` 캠페인 지도/HUD(Phase 5~6)를 순차 검증합니다.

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
| **환경 & 특수 렌더 패스** | `precomputed_atmosphere.rs`, `fft_ocean.rs`, `StoneAge/src/render_pass/*` | **승격 이식** | `engine_render::passes` (대기 LUT/바다 Compute GLSL→SPIR-V 즉시 흡수; Landscape/Grass/Face/FX 표면 셰이더는 `Clustered Forward+` Slang으로 수식 이식) |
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
- **Camera-Relative 정밀도 규약 (Phase 0-B 적용 완료):** `DrawItem`은 `world_matrix`/`prev_world_matrix`와 함께 CPU(`sim_world::extract`)에서 `f64`로 `(entity_pos - camera_pos)`를 **먼저 뺀 뒤 `f32`로 변환**한 `camera_relative_matrix` / `prev_camera_relative_matrix`를 저장합니다 (`f32` 캐스팅 후 셰이더에서 빼면 정밀도가 손실되므로 금지).

### 5.4 결정론적 `SimWorld` 내부 구조 (`sim_world`)
- `EntityTable`: `slotmap::SlotMap` + `EntityId ↔ hecs::Entity` + min-index 프리 리스트로 복제/스냅샷 복원 후 동일 ID·할당 순서 보장.
- `ComponentRegistry`: `BTreeMap` 등록으로 복제·JSON 조회·부분 패치·`BLAKE3` 해시 순서 고정 (`-0.0 → +0.0` 정규화 포함).

---

## 6. 리소스 제작 3원화 & 웹 브라우저 데이터 시각화 (`Data Atlas`)

| 도메인 | 포함 대상 | 저작 도구 (단일 진실 원천) | 사람 시각화 · 검수 방식 | AI 품질·이터레이션 안전장치 |
| :--- | :--- | :--- | :--- | :--- |
| **Domain 1: 3D · 공간 · 타임라인** | `mesh`, `animation_layers`, `model`(콜리전·소켓·머티리얼 슬롯), `effect(fx)`, `game_scene`, `scenario` | **Blender 5.3** (`blender_addon_v2` + `blender-mcp`) | Blender 뷰포트 + **엔진 Live-Link 창** + 4방향 턴어라운드 시트 PNG | `re3d.inspect_blend_health`, `re3d.validate_humanoid_rig`, `mesh.ingest_raw`(피벗·스케일·디시메이트·PBR 클램프·1.75m 실루엣 비교), `.hfield` 동시 추출 |
| **Domain 2: 비공간 데이터 · 메타데이터 · 2D** | 캐릭터/아이템/무기/프롭 스탯, 아키타입 상속, `ai_profiles`, 레시피/테크트리, 스폰 테이블, 스토리렛, EN/KR 로컬라이제이션, `.matinst`, `.bank`(Foley+`.scd`), `asset_manifest`/태그, **2D 스프라이트 시트·아틀라스·타일맵 JSON(Aseprite/Tiled/LDtk 등)** | **순수 텍스트 JSON/TOML + PNG** (`data.blend` 폐지) + `supercollider-mcp` `.scd` | **`tools/visualize_data.py` & `engine_cli atlas`** (웹 브라우저 `Data Atlas` — 2D 스프라이트/타일 프리뷰 포함) | JSON Schema 검증, 아키타입 상속, `sim-balance` 1,000회 병렬 몬테카를로 리포트, **Foley+`.scd` NRT 하이브리드 레이어**, LUFS/TruePeak/3대역/루프 클릭 정량 분석 |
| **Domain 3: UI** | 레이아웃, 위젯 트리, 스타일, UI 텍스처 | **`sim_kits::ui_core` 선언형 코드/데이터** + Python 프로시저럴 텍스처 스크립트 | `query.ui_tree` JSON 덤프 + 라이브 핫리로드 프리뷰 창 | `SlotMap` 2-Pass 레이아웃, 둥근 부모 마스크 보존, 한글 TTF 자동 감지 + 4× 팽창/S-커브 LUT |

### 웹 브라우저 `Data Atlas` 핵심 뷰 (Phase 1 구축, 서버리스 정적 HTML 및 로컬 서버 겸용)
1. **에셋 갤러리 & 역참조 그래프 뷰:** 썸네일/턴어라운드 PNG, 삼각형/본/콜리전/VRAM 배지, 태그 필터 검색, 수정 시 영향 범위(`--impact`) 인터랙티브 DAG 그래프.
2. **게임 데이터 · 밸런스 · NPC AI 뷰:** 아키타입 상속 트리, 아이템/스킬/프롭 비교 테이블, 테크·레시피·스토리렛 노드 그래프, Utility AI 응답 커브 플롯, **`NeuralMemoryGraph` 시냅스 / 8대 `AffectDrive` 레이더 / `Volition` 임계치 인스펙터**, `SimWorld sim-balance` TTK/승률/자원 소모 차트.
3. **오디오 오디션 & 음향 분석 뷰:** `<audio>` 즉시 재생, 파형 및 루프 Zero-Crossing 경계 확대 그래프, 3대역 스펙트럼·LUFS/TruePeak 게이지, 원본 `.scd` 레시피 열람.
4. **로컬라이제이션 · 진단 · AI 플레이테스트 뷰:** EN/KR 키 병렬 대조표, `Diagnostic`(Error/Warning/Info + `fix_hint`) 필터 보드, **`FlightRecorder` 인과 타임라인 · `Game-Feel`/`ImpactSync` 타이밍 차트 · `FunProxyReport` 긴장-이완 페이싱 파형 & `TemporalFilmstrip` 뷰어**.

---

## 7. SPIR-V 셰이더 파이프라인 규격 (`ADR-002` v2.4 개정)

- **단일 백엔드:** `engine_render`는 `.spirv`와 `spirq` 리플렉션 JSON만 읽습니다.
- **Slang-First (`shaders/slang/`):** 모든 신규 셰이더와 **`Hybrid G-Buffer Deferred` / `Forward Translucent` / `Camera-Relative` / `Bindless` 기반 월드 서피스 셰이더**(G-Buffer Static/Skinned, Landscape, Grass, Face, Stylized FX, Sprite2D 등)는 `*.slang` → `slangc -target spirv -profile spirv_1_5 -matrix-layout-column-major` → `.spirv` + `spirq` 리플렉션 검증으로 작성합니다.
- **패스 독립 Compute · 라이팅 · Post-FX GLSL 병행 (`shaders/glsl/`):** 레거시 `VkRenderPass`에 묶이지 않은 **`RustEngine3D`의 Compute / 라이팅 / LUT / Post-FX GLSL**(`Hi-Z Cull`, `GTAO Bent Normal`, `SSR`, `SSGI`, `Tiled/Clustered Deferred Lighting Composite`, `Precomputed Atmosphere` LUT, `FFT Ocean`, `Froxel Fog`, `Bloom`, `TAA`, `16-bit Pixel Art`, `ToneMapping`, `DoF`, `Font`)은 `glslangValidator -V` → `.spirv` + 동일한 `spirq` 리플렉션 검증으로 병행 이식·컴파일합니다.
- **공통 쿠킹 불변식:** PushConstant 블록 크기 `≤ 128 bytes`, `mat3` 16B 정렬 경계, 디스크립터 바인딩 테이블 정합성 자동 검사.
- **환경 검증 (`Phase 0-B` 적용 완료):** `glslangValidator 14.3.0`(Vulkan SDK `1.3.290.0`)과 고정 버전 `slangc v2026.24.2`를 설치 완료했으며, `engine_pipeline::cook_shd`가 `SLANGC`/`GLSLANG_VALIDATOR` 환경 변수·`PATH`·로컬 설치 경로를 자동 탐색하고 `spirq 1.3.0` 리플렉션으로 검증합니다.

---

## 8. 핵심 런타임 확장 규약 (v2.1 확정: 멀티스레딩 · 보안 스트리밍/네트워크 · 차세대 렌더링 · 다장르 대응)

### 8.1 `Hybrid SimWorld` (순수 ECS 만능주의 배제)
- **대량 공간/물리/군집 객체 (약 60%):** `hecs` ECS 컴포넌트 스토리지 사용.
- **전역 규칙 · 경제 · 퀘스트 · 진행 상태 (싱글톤성 도메인):** `SimWorld` 내부의 명시적 **`Typed World Resources`** 구조체로 관리.
- **UI 트리 · 장착/탑승/부모-자식 관계:** `SlotMap` 아레나 및 명시적 **`RelationTable`** 사용.
- **Sim vs Cosmetic 분리:** 파편·연기·발자국 같은 순수 시각 효과는 로컬 코스메틱 월드로 격리해 `SimWorld`의 `EntityId` 할당기·`SeededRng`·`BLAKE3` 해시를 오염시키지 않습니다.

### 8.2 3단 결정론 멀티스레딩 규약
1. **Sim ↔ Render 파이프라이닝 (2-Frame Ring):** `Sim Thread`가 Tick `N+1`을 계산하는 동안 `Render Thread`는 불변 `RenderFramePacket(N)`을 읽어 RenderGraph 컴파일 및 Vulkan 커맨드 버퍼 병렬 기록을 수행합니다 (공유 `Mutex` 0%).
2. **로직 내부 병렬화 (`rayon` Gather-Apply 필수):** `par_iter` 스레드 안에서 `Mutex`로 월드 상태를 직접 변경하는 것을 **엄격히 금지**합니다. 대량 연산(RTS 시야/길찾기, AI 유틸리티 점수, 포즈, 컬링)은 반드시 **`① Read-Only 병렬 읽기 → ② (EntityId, Delta) 수집 및 정렬 → ③ 단일 스레드 결정론 반영`**으로 작성합니다.
3. **비동기 IO & GPU 업로드:** `VirtualAssetIo` 백그라운드 디코드 워커 풀 → **Vulkan Dedicated Transfer Queue + Timeline Semaphore** 업로드 → 준비 완료 시 Bindless 슬롯 원자적 스왑(프레임 드랍 0ms).

### 8.3 네이티브 보안 스트리밍 · 업로드 · 멀티플레이 경계 (`ADR-007`)
- **직접 `std::fs` 금지 & 의존성 역전(DAG 준수):** 순환 의존성을 막기 위해 읽기 전용 **`VirtualAssetIo` 트레이트는 하위 경계(`core_schema` 또는 `engine_render::io`, 네트워크/윈도우 의존성 0%)**에 정의하고, 구체 구현체(`LocalFsProvider` → `PakChunkProvider` / `HttpCdnStreamCache`)는 `engine_runtime::vfs` 또는 `engine_cli`에서 주입합니다. 시뮬레이션·렌더·게임 로직은 파일시스템을 직접 열지 않습니다.
- **네이티브 4중 보안 모델 (웹 브라우저 대비 동등 이상 안전성 + 무제약 용량):**
  1. 순수 Rust **`rustls` (TLS 1.3)** 전송 (C OpenSSL 메모리 취약점 배제).
  2. **`ed25519-dalek` 서명된 `asset_manifest.json`** 검증 후 청크 다운로드.
  3. **스트리밍 `BLAKE3` 청크 무결성 검증** 통과 바이트만 파서·마운트 진입 허용.
  4. **`unsafe_code = "forbid"` Rust 디코더 + 크기/해상도/재귀 한도 + Data-Only 패키지** (실행 코드 `.dll`/`.so` 다운로드 금지, 평면 Content-Addressed 캐시 파일명으로 `../` 경로 탐색 원천 차단, 원자적 tmp→rename & LRU 디스크 상한).
- **즉시 플레이 UX:** 내장 초경량 Placeholder(1×1 색상, 바운딩 프록시, 무음)로 즉시 부팅 → 카메라 거리/가시성 우선 다운로드 → `0ms` Bindless 스왑.
- **보안 업로드:** 클라우드 세이브·리플레이·텔레메트리·UGC는 로컬 JSON Schema & 용량 검증 + `BLAKE3` 체크섬 헤더 + 인증된 Presigned PUT / QUIC 스트림으로 전송.
- **소규모 멀티플레이 어댑터 (`quinn` / `renet` / `ggrs`):** 모든 게임 로직 입력은 직렬화 가능한 **`(Tick, PlayerId, InputFrame)`** 버퍼만 소비합니다.
  - **서버 권한 + 클라이언트 예측/롤백(FPS/RPG/협동) 및 동일 타겟 리플레이:** 기본 `f32` `SimWorld` + `WorldSnapshot` + `BLAKE3` 검증으로 즉시 동작.
  - **크로스 아키텍처(`x86_64 ↔ ARM64`) 순수 입력 락스텝(RTS):** FMA/초월함수 1-ULP 편차를 막기 위해 `rapier3d` `enhanced-determinism` 및 엄격한 IEEE-754/소프트 수학 규약을 추가 활성화해야 합니다.

### 8.4 현대적 렌더링 파이프라인 (`Hybrid G-Buffer Deferred + Indirect + Bindless`) · 차세대 패스 · 3계층 NPC AI

```mermaid
flowchart LR
    subgraph InternalRes["InternalRenderExtent (0.5x~1.0x + Negative Mip Bias)"]
        Cull["Hi-Z Cull Compute\n(vkCmdDrawIndexedIndirectCount)"] --> GBuf["G-Buffer Base Pass (4-MRT, Slang, Bindless Set 0)\nStandard/Skinned/Triplanar/CDLOD/Foliage/Face/Stamp"]
        GBuf --> Decal["Deferred Decal Pass\n(표면 속성 덮어쓰기)"]
        Shadow["Camera-Relative CSM / DPSM\n+ Contact Shadows"] --> Light["Tiled/Clustered Deferred Lighting\n(5 ShadingModelId + GTAO/SSR/SSGI + Dynamic IBL)"]
        Decal --> Light
        IBL["Dynamic Cubemap LightProbe\n(Convolve/Prefilter/Blend)"] --> Light
        SSGI["GTAO BentNormal / SSR / SSGI\n(optional VK_KHR_ray_query & DDGI-lite)"] --> Light
        Light --> Sky["Bruneton Atmosphere Sky\n(Compute 6-LUT + Aerial Perspective)"]
        Sky --> Fog["Clustered 3D Froxel Fog"]
        Fog --> Trans["Forward Translucent Pass\n(Compute FFT Ocean/Water/Waterfall, Stylized FX, GPU Particles)"]
        Trans --> PostIn["Internal Post-FX\n(Velocity Motion Blur + Physical Bokeh DoF)"]
    end
    PostIn --> Up["TAAU + HDR-Safe AMD RCAS\n(RenderUpscaler trait: FSR/XeSS/DLSS)"]
    subgraph DisplayRes["DisplayOutputExtent (1.0x Native)"]
        Up --> FinalPost["CoD Dual-Filter Bloom / God-Rays / Auto-Exposure\nAgX & ACES ToneMap / 32^3 LUT / Outline / 16-Bit Retro"]
        FinalPost --> UI["Native UI (swash Font) / Sprite2D / DebugWire\n& Live 2D/2DArray/3D/Cube AOV Inspector"]
    end
```

- **메인 렌더링 축 (`v2.5` — `StoneAge`/`RustEngine3D` 100% 패리티 + 차세대 확장):** UE5 등 현대적 엔진 표준과 동일하게 **Vulkan 1.3 `DynamicRendering` + `Synchronization2` 기반 `Hybrid G-Buffer Deferred`**를 채택하고, 레거시 `VkRenderPass`/`VkFramebuffer` 폭발·드로우별 개별 DescriptorSet·셰이더별 Rust 보일러플레이트 매크로(`impl_push_constant_with_base!`)를 전면 제거합니다.
  - **이중 해상도 `RenderGraph` (`InternalRenderExtent` ↔ `DisplayOutputExtent`):** `Phase 7-A`부터 내부 3D 렌더 해상도(`0.5x~1.0x`, Halton Jitter + Negative Mip Bias)와 출력 디스플레이 해상도(`1.0x`, UI/한글 폰트 블러 0%)를 분리하여 **`TAAU` + AMD `FidelityFX RCAS`** 및 **`RenderUpscaler` 플러그인 트레이트(`FSR 2/3` / `XeSS` / `DLSS`)**를 기본 수용합니다.
  - **GPU-Driven Indirect Draw:** 통합/아레나 VB·IB + `InstanceData` SSBO + Reversed-Z `Hi-Z` 피라미드 + `hiz_cull.comp` 프러스텀/오클루전 컬링 → `vkCmdDrawIndexedIndirectCount`(미지원 시 `vkCmdDrawIndexedIndirect` 폴백).
  - **전역 `Set 0` Bindless & 데이터 드리븐 `MaterialData` SSBO:** Camera/Frame UBO, Instance SSBO, **임의 크기 `MaterialData` SSBO(128B PushConstant 한계 돌파)**, Current & Previous Bone Palette SSBO, Tiled/Clustered Light SSBO, Bindless `Sampler2D[]` + Mip Bias Samplers.
  - **컴팩트 4-MRT G-Buffer + Reversed-Z Depth (`near=1.0`, `far=0.0`):**
    - `RT0` (`SceneAlbedo`): BaseColor RGB + 압축 Emissive
    - `RT1` (`SceneMaterial`): Roughness, Metallic, Octahedral Vertex Normal
    - `RT2` (`SceneNormal`): World Normal + `ShadingModelId`(`DefaultLit`, `Subsurface/Face`, `Foliage`, `Stylized/Toon`, `Unlit`)
    - `RT3` (`SceneVelocity`, `RG16F`): CPU `f64` Camera-Relative 차분 + 이전 프레임 본/바람 변위 기반 정밀 2D 모션 벡터
    - `SceneDepth` (`D32_SFLOAT`): Reversed-Z 깊이
- **디퍼드 데칼 · 화면 공간 GI 우선 · 동적 IBL · 하드웨어 RT 선택 슬롯:**
  - `Deferred Decal`로 충격 흔적/장판 예고/오염을 조명 전 G-Buffer에 직접 투사합니다.
  - `RustEngine3D`의 **화면 공간 스택(`GTAO + Bent Normal`, 시간축 `Hi-Z SSR`, `SSGI`) + 시분할 동적 큐브맵 `LightProbe`(컨볼루션/프리필터/블렌드)**를 순수 Compute 패스로 우선 완성하고, `VK_KHR_ray_query` 하드웨어 RT 및 월드 공간 `DDGI-lite` 프로브는 `RenderFeature` 선택 확장 슬롯으로 유지합니다.
- **환경 · 바다/물 · 반투명 · 2D 예외 경로:**
  - Compute **Bruneton `Precomputed Atmosphere`(6종 LUT + 태양/달/별/구름 스카이 돔 + Aerial Perspective)**, 클러스터 로컬 광원 산란 통합 **3D `Froxel Volumetric Fog`**, Shared-Memory Compute **`FFT Ocean` + 통합 `water_surface.slang`(바다·호수·강·폭포·동굴 수면 굴절/흡수/SSS/포말/빗방울 파문)**, `CosmeticWorld` GPU Compute 파티클/리본 트레일(`vkCmdDrawIndirect`, Sim `BLAKE3` 오염 0%)을 `RenderFeature`로 연결합니다.
  - 순수 2D 게임은 G-Buffer 노드를 비활성화해 `RenderGraph`가 자동 컬링(`0ms`)합니다.
- **모듈형 시네마틱/아티스틱 Post-FX:** `render_final.frag`(874줄 단일 패스)를 독립 토글 가능한 Compute `RenderFeature` 체인(**`TAAU + RCAS`**, **타일 최대 속도 `Velocity Motion Blur`**, **5-tap 오토포커스 + 12-tap Vogel 보케 `DoF`**, **Karis + CoD Dual-Filter 5-Mip Tent `Bloom`**, **태양/달 방사형 `God-Rays`**, **낮/동굴/밤 보정 로그 루마 `Auto-Exposure`**, **`AgX Punchy` & `ACES Filmic` 듀얼 톤매퍼**, **`32³` 3D Color Grading LUT**, **Vignette**, **Sobel `Stylized Ink Outline`**, **지터 보정 `16-Bit Retro Pixel-Art`**)으로 분해합니다.
- **3계층 NPC AI:** ① 60Hz 결정론 반사(`UtilityBrain` + 초소형 `neural`), ② 1~5Hz 결정론 전술/서사(`NpcMind` + `StoryletDirector`/GOAP), ③ 오프라인 LLM 생성 + `SimWorld` 10만 틱 검증 후 정적 데이터화(선택형 로컬 소형 모델도 `SimWorld` 밖 비동기 `EngineCommand` 제안자로만 격리). 오브젝트는 **Smart Object Affordance 태그**로 상호작용 가능성을 선언합니다.

### 8.5 5대 장르(`RPG`, `FPS`, `RTS`, `2D Sprite`, `Flight Sim`) 공통 유연성 규약
1. **`Controller (PlayerId)` ↔ `Pawn/Entity` 분리:** 1인칭 몸체(FPS + 스냅샷 히트박스 리와인드), 3인칭 캐릭터(RPG), 유닛 선택 그룹(`SelectionSet`, RTS), 6-DoF 기체(비행 시뮬) 모두 동일 입력 경계로 제어.
2. **6-DoF 쿼터니언 회전 적분:** 피치 ±90° 수직 상승/360° 롤 기동에서 짐벌락 원천 차단.
3. **`Camera-Relative Rendering` (Phase 0-B 첫 셰이더부터 필수):** `SimWorld::extract_render_packet` 단계에서 CPU가 정수 `ChunkCoord(i32×3)` 차이 또는 `f64`로 `(world_pos - camera_pos)`를 **먼저 계산한 뒤 `f32`로 변환**해 `RenderFramePacket`과 GPU 셰이더에 전달합니다 (`f32` 선변환 후 뺄셈 금지). 이를 통해 100km+ 대규모/비행 월드 좌표 떨림을 제거합니다.
4. **2D / HD-2D 1급 지원:** `RenderFramePacket`에 **`SpriteBatch` / `TileChunk`**(Y-Sort, Z-Layer, 픽셀 스냅)와 직교 카메라(`orthographic_lh_reverse_z_vk`)를 기본 포함하고, `sim_kits` 내 `NavGrid` / `FlowField+Boids` / `Aerodynamics`는 장르별로 선택 조합합니다.

### 8.6 `StoneAge` / `RustEngine3D` 그래픽스 파이프라인 100% 패리티 & 차세대 확장 매핑표 (`v2.5`)

| 도메인 | `StoneAge` + `RustEngine3D` 원본 파이프라인 | `ubuntunux-engine` (`v2.5`) 이식 및 차세대 고도화 명세 | 단계 |
| :--- | :--- | :--- | :---: |
| **1. 컬링 & 가시성** | `depth_prepass.rs` + `generate_min_z.comp` + CPU 드로우 루프 | 통합 지오메트리 아레나 + `InstanceData` SSBO + Reversed-Z `Hi-Z` 피라미드 + **`hiz_cull.comp` GPU-Driven Indirect Draw(`vkCmdDrawIndexedIndirectCount`)** + **`STBN` 무튀김 LOD(`LOD0..3`/`HLOD`/Octahedral Impostor)** | `7-B` |
| **2. 서피스 도메인 전체 (`StoneAge/src/render_pass/*`)** | ① `render_object.glsl`/`Standard.glsl`(+Unlit Emissive) ② `TriplanarBasic.glsl` ③ `render_landscape.glsl`(5레이어 Biplanar/Stochastic) ④ `VegetationShader.glsl`·`render_grass.glsl`(캔틸레버 바람) ⑤ `render_character_face.glsl`(분리형 표정 UV) ⑥ `render_stylized_fx.glsl`(절차적 화염/오라) ⑦ `render_cave_wall_mural.rs`(더티 스탬프 RT) | **Rust 보일러플레이트 0줄 데이터 드리븐 Slang 서피스 아키타입 + `MaterialData` SSBO(128B 한계 돌파) + 전역 `Set 0 Bindless`:** `gbuffer_standard`, `gbuffer_skinned`(65-bone), `gbuffer_triplanar`, `gbuffer_landscape_cdlod`(5레이어 Stochastic + **`CDLOD` 지오모핑 & `Hole Mask`**), `gbuffer_foliage_wind`(GPU 인스턴싱 + 이전 프레임 바람 `SceneVelocity`), `gbuffer_character_face`(`Subsurface`), `forward_stylized_fx`, 범용 `DynamicSurfaceStampFeature` | `7-B`, `7-D` |
| **3. G-Buffer & 데칼** | 4-MRT + Reversed-Z `SceneDepth`, 레거시 `VkRenderPass` (데칼 없음) | VK1.3 **`DynamicRendering`(`LOAD_OP_CLEAR`)** + `L1VramPool` Transient 앨리어싱 + **신규 `Deferred Decal` 패스** | `7-A`~`7-C` |
| **4. 그림자 (`CSM` + `DPSM`)** | 4-Cascade `CSM`(`2×2` PCF) + 최대 4개 포인트 `DPSM`(`2048×1024`) | **`Camera-Relative` 텍셀 스냅 안정화 4-Cascade `CSM`** + Indirect 컬링 다중 로컬 광원 **`DPSM`/Spot Atlas** + **Screen-Space Contact Shadows** (+ `VK_KHR_ray_query` 확장 슬롯) | `7-C` |
| **5. AO · GI · 반사 · 동적 IBL · 라이팅** | `render_shadow_ao`(GTAO), `render_ssr`, `render_ssgi`, `RenderContext_LightProbe`(시분할 큐브맵 + `convolve`/`prefilter`/`blend`), `composite_gbuffer` | 전 과정 **Compute 승격**(`GTAO Bent Normal`, 시간축 `Hi-Z SSR`, `SSGI`, 동적 큐브맵 IBL) + **`Tiled / 3D-Clustered Deferred Lighting`**(수백 개 동적 광원, `ShadingModelId` 5종) + `DDGI-lite`/`VK_KHR_ray_query` 확장 슬롯 | `7-C` |
| **6. 하늘 · 대기 · 볼류메트릭 포그** | Bruneton `precomputed_atmosphere/*`(6종 프래그먼트 LUT + 스카이 돔 + Aerial Perspective) + `volumetric_fog_inject/integrate.comp` | Bruneton 6종 LUT **Compute 베이커**(`studio_web` 실시간 파라미터 연동) + `Sky & Aerial Perspective` + **클러스터 로컬 광원 산란 통합 3D `Froxel Volumetric Fog`** | `7-D` |
| **7. 바다(`FFT Ocean`) & 통합 물(`Water`)** | `fft_ocean/*`(스펙트럼/Slope Variance 3D LUT/IFFT/빗방울 파문/야코비안 폼) + `render_water`/`ocean_water_shading`(호수/강/**폭포**/동굴 수면) | Shared-Memory Compute **`FFT Ocean`(`fft_ocean.comp`)** + 바다·호수·강·폭포·동굴 물 단일 Slang **`water_surface.slang`**(굴절/Beer-Lambert 흡수/파도 마루 SSS/해안선 포말/SSR·IBL) | `7-D` |
| **8. GPU 파티클 & 반투명 VFX** | `update_gpu_particle.comp` + `compute_gpu_particle_count.comp` + `render_particle.*` + `render_forward` | **`CosmeticWorld` 격리(Sim 해시 오염 0%)** + `particle_sim.comp` & **`vkCmdDrawIndirect` GPU 파티클/무기 리본 트레일**(소프트 깊이 페이드·깊이 충돌) | `9-B` |
| **9. 업스케일러(`TAAU`+`RCAS`) & Post-FX** | `render_taa` + `render_motion_blur` + `render_final`(874줄 단일 패스: RCAS, DoF, Bloom, God-Rays, Auto-Exposure, AgX/ACES, 32³ LUT, Vignette, Sobel Outline, 16-Bit Retro) | **이중 해상도(`InternalRenderExtent` `0.5x~1.0x` ↔ `DisplayOutputExtent` `1.0x`)** + 모듈형 Compute `RenderFeature` 체인: ① **`TAAU` + HDR AMD `RCAS`** + **`RenderUpscaler` 트레이트(`FSR`/`XeSS`/`DLSS`)** ② 타일 최대 속도 **`Velocity Motion Blur`** ③ **`Physical Bokeh DoF`** ④ **`HDR Bloom`** & **`Sun/Moon God-Rays`** ⑤ **`Auto-Exposure` + `AgX`/`ACES` + `32³` LUT + Vignette** ⑥ **`Stylized Ink Outline`** & **`16-Bit Retro Pixel-Art`** | `7-A`, `7-E` |
| **10. 네이티브 오버레이 & AOV 인스펙터** | `render_ui`, `render_font`(`swash`), `render_debug_line`, `render_bound_box`, `selected_object`, `render_debug_target_overlay` | **네이티브 `1.0x` 해상도** `UI 2D` + `swash` 한글 폰트 + `Sprite2D/TileChunk`, `3D Debug Wireframe & Selection Outline`, **`Live RenderGraph AOV Inspector`**(2D/2DArray/3D Froxel/Cube IBL 실시간 열람 & `capture-filmstrip`) | `7-A`, `7-F` |

---

## 9. 확장성 및 런타임 동적 재구성 아키텍처 (`ADR-009`)

기능 추가와 런타임 중 변경을 쉽게 만들면서도 `unsafe_code = "forbid"`, `BLAKE3` 결정론, `ADR-007` Data-Only 보안을 훼손하지 않기 위해 **3중 추상화**를 채택합니다. (`dlopen` `.dll`/`.so` 동적 로드는 Rust ABI 불안정·`hecs` `TypeId` 불일치·보안 위반 때문에 배제)

1. **고정 페이즈 `SimPlugin` & `SimSchedule` (`sim_world`):**
   - `step()` 하드코딩을 제거하고 결정론적 8페이즈 파이프라인(`InputIngest → PreSimSnap → AiPerception → AiDecision → GameplayRules → MotorAndPhysics → PostSimReconcile → FrameExtract`)으로 분리합니다.
   - 모든 시스템은 고유 ID, 등록 페이즈, 런타임 ON/OFF 플래그(`EngineCommand`), CPU 소요 시간 텔레메트리를 가지며 새 기능은 `SimPlugin` 구현만으로 추가됩니다.
2. **런타임 전략 핫스왑 (`BehaviorRegistry` + 세대 캐시형 `TuningParam<T>`):**
   - 이동 모드(`Ground`, `Swim`, `Climb`, `Flight6DoF`, `Ragdoll`), 카메라 리그(`SpringArm`, `FirstPerson`, `RtsTopDown`, `CinematicTrack`), AI 스코어러를 전략 트레이트/열거형 레지스트리에 등록해 실행 중 엔티티 단위로 즉시 교체합니다.
   - `TuningParam<T>` 핸들은 `TuningStore` 세대 카운터가 바뀔 때만 갱신(`O(1)` 읽기)되어 `engine_runtime::bridge` / `studio_web`에서 즉시 튜닝됩니다.
3. **선언형 `RenderFeature` 플러그인 노드 (`engine_render`):**
   - `FroxelVolumetrics`, `FftOcean`, `Atmosphere`, `PixelArt16Bit`, `GaussianSplatPass`, `RayQueryGI`, `DebugOverlay`는 모두 `RenderFeature`(`declare_resources` + `record`)를 구현합니다.
   - 기능 토글, 그래픽 품질 변경, `.spirv` 핫리로드 시 `RenderGraph`가 서브-밀리초로 재컴파일되며 미사용 Transient RT 메모리를 즉시 회수합니다.

---

## 10. 스트리밍 월드 캐시 · 4-Lane 로딩 · 무튀김(Zero-Pop) LOD 아키텍처 (`ADR-010`)

런타임 다운로드 기반 오픈월드에서 **안정적인 캐시·로딩 스레드·매끄러운 LOD·높은 성능**을 보장하기 위한 현대적 표준 규약입니다.

### 10.1 3계층 스트리밍 캐시 (`L3 ↔ L2 ↔ L1`)
| 계층 | 구조 및 정책 | 핵심 효과 |
| :--- | :--- | :--- |
| **`L3` Disk CAS 캐시** | `ed25519` 서명 매니페스트 + `BLAKE3` 청크 검증 + `LZ4`/`Zstd` 압축 저장 + 원자적 `temp → rename` 저널 + 필수 에셋 핀(Pin) + LRU/LFU 디스크 상한 | 크래시 안전, 변조 차단, 재실행 시 즉시 히트 |
| **`L2` RAM 우선순위 & 취소 큐** | 매 프레임 **`Screen-Space Solid Angle` + 카메라 이동 벡터 예측 원뿔(Velocity Cone)**로 점수 재계산. **Epoch 태그**로 시야 이탈·오래된 요청을 디코드/업로드 전 즉시 취소 | 고속 이동/텔레포트 시 대역폭·워커 스래싱 방지 |
| **`L1` VRAM 서브 할당 풀** | `gpu-allocator`로 `64~256MB` 블록 서브 할당 + 프레임당 전송 바이트 상한 + `N`-프레임 펜스 지연 해제 + **Mip-Tail-First DDS(`≤ 64×64` 기본 내장, 상위 밉만 스트리밍 후 `VkTimelineSemaphore` Bindless 원자적 스왑)** | 런타임 `vkAllocateMemory` 스터터 `0ms`, 검은 텍스처/팝핑 제거 |

### 10.2 4-Lane 락-프리 로딩 스레드 파이프라인
1. **Lane 1 (`NetIO`):** `quinn` QUIC / HTTP Range 멀티플렉싱 다운로드, 우선순위 선점(Preemption), 이어받기.
2. **Lane 2 (`Decode/Decompress Pool`):** 크기 제한(Bounded) RAM 백프레셔를 갖는 `LZ4`/glTF/BCn/Ogg 워커 풀(OOM 버스트 방지).
3. **Lane 3 (`Vulkan Dedicated Transfer Queue`):** 스레드 로컬 `VkCommandPool`(`VK_QUEUE_TRANSFER_BIT`) + `VkTimelineSemaphore` + `Synchronization2` 큐 패밀리 소유권 이전(렌더 스레드 대기 `0ms`).
4. **Lane 4 (`WorldCellStreamer` + 물리 바닥 안전 락):** 고해상도 비주얼보다 `.hfield`/`CollisionBVH`를 예측 원뿔 따라 선행 스트리밍하며, 극단적 속도/텔레포트 미로딩 구간 진입 시 해석적/저해상도 베이스 지형으로 클램프해 **낙하 버그를 원천 차단**합니다.

### 10.3 무튀김(Zero-Pop) 최신 LOD 4대 기법
1. **`SSE`(Screen-Space Error) + `±10%` 히스테리시스 데드밴드:** 단순 거리 기준 대신 화면 픽셀 오차로 LOD를 선택하고 경계 왕복 깜빡임을 제거합니다.
2. **`STBN`(Spatio-Temporal Blue-Noise) 스크린 도어 디더 크로스페이드(`0.25~0.4s`):** 전환 프레임 동안 구/신 LOD를 상호 보완 블루노이즈 알파 마스크로 `Hi-Z Prepass + Clustered Forward+`에 동시 렌더해 반투명 정렬 비용 없이 자연스럽게 녹아들게 전환합니다.
3. **`CDLOD` 지형 정점 지오모핑:** 지형 클립맵 링 경계에서 버텍스 셰이더가 높이와 격자를 연속 모핑하여 균열·지형 팝핑을 `0%`로 낮춥니다.
4. **`meshopt` 시임 잠금 `LOD0..3` + 셀 `HLOD` + Octahedral Impostor:** 쿠커(`cook_3d`)가 노멀/UV 시임을 보존해 자동 LOD를 굽고, 중거리 프롭 클러스터는 단일 드로우콜 `HLOD`로 병합하며, `500m~50km` 숲/랜드마크는 노멀·깊이 패럴랙스 Octahedral Impostor 아틀라스로 렌더링합니다.

---

## 11. `StoneAge` 진화형 NPC AI 6대 서브시스템 규격 (`sim_kits::agent_ai`)

`StoneAge @ 86d8e2d7`의 `behavior/`(`32,591 LOC`, 2026-12-26~27 최신 개선 포함)를 GPU/IO 의존성 0%의 **단일 파일 `≤ 600 LOC` 모듈 6종**으로 분리·이식했습니다 (`ubuntunux-engine/crates/sim_kits/src/agent_ai/`).

1. **`dna.rs` (`AgentDna` — 선천 기질 & 생리):**
   - 대사/피로/추위 민감도/통증 내성/자연 치유율 + 기질 축(`nurturing`, `curiosity`, `caution`, `attachment`, `autonomy`, `resilience`) + 시냅스 학습률(`plasticity`). 텍스트 `.data` 프로필 상속(`merge_with_base`) 및 실시간 핫리로드.
2. **`synapse.rs` + `interpreter.rs` (`NeuralMemoryGraph` & 수면 공고화):**
   - 자극과 행동 사이의 은닉 호르몬 계층인 **8대 `AffectDrive`**(`Survival`, `Safety`, `Warmth`, `Bond`, `Caregiving`, `Mastery`, `Rest`, `Distress`).
   - 부호 있는 **`SynapseEdge`**(`stimulus → AffectDrive`) 및 **`ActionSynapseEdge`**(`AffectDrive → Desire`), 습관화 감쇠(Habituation), 수면 중 가지치기(Pruning), 그리고 인생 사건(상처·구조·소중한 선물)을 영구 기억시키는 **장기 강화(`LTP`, `_is_permanent`)**.
3. **`self_monitor.rs` (`SelfMonitor` — 원심 복사 피드백 루프):**
   - 행동 개시 시 내감 스냅샷(`InteroceptiveSnapshot`)과 기대 완화량(`expected_relief`)을 갖는 `ActionEpisodeTrace`를 기록하고, 진행 중/완료/중단 시점의 실제 상태 변화를 평가해 시냅스 가중치를 자율 보정합니다(무용감 습관화, 위안 포화, 안심 감소).
4. **`volition.rs` (`VolitionEvaluator` — 자율 의지 & 설명 가능한 거절):**
   - 감정 벡터·DNA·유대/신뢰·배고픔/피로·위험도를 종합해 `_compliance` vs `_resistance`를 저울질하고 **`AcceptWarm | AcceptReluctant(VolitionReason) | Refuse(VolitionReason)`**을 반환합니다.
   - `RecentRefusalState`가 직전 거절 맥락과 반복 요구 횟수를 기억해 재요청 저항/마지못한 양보 및 후속 대화의 거절 이유 설명을 생성합니다.
5. **`utility_scorer.rs` + `play_pattern.rs` + `wardrobe.rs` (5중 점수 융합 · 리듬 · 개인 취향):**
   - **`G_capability × M_growth × M_goal × M_memory × M_neural`** 5중 곱셈 융합.
   - 깜빡임 방지 리듬(`commitment_plateau_sec`, `inertia_bonus`, `reaction_delay_sec`, 일주기/수면 관성 커브, `Rest Sanctuary` 휴식 보호 게이트), 플레이어 반복 행동 학습(`PlayPatternTracker`), 그리고 **날씨·맥락·유대·도덕 축·감성 가치 기반 개인 옷장/선물 장착 AI(`EquipNow` vs `KeepInInventory`)**.
6. **`mind.rs` + `storylet.rs` + `somatic.rs` (전역 기억 · 스토리렛 · 비언어 신체 표현):**
   - 씬 전환을 넘어 유지되는 `NpcMind`(`OffMapSimState` 외출 시뮬, `BodyHistoryState` 상처/흉터 외형 각인, `GoalHierarchy`, 소지품 인계), 감정 밸런스 기반 **`StoryletDirector`**(`EverydayWarmth / Friction / Milestone / Crisis`, `AmbientBeat` 다자 안무·`_released_actor_keys` 핸드오프 vs `ScenarioEpisode`, `ControlMode` 완전 격리).
   - **Somatic & 무대사(Zero-Dialogue) 계층:** 전방 FOV 시선(`115°/s`, 후방 반구 감쇠), 우선순위 스택형 `SplitFaceExpression`, 이동 가능 상체 표현 레이어, **`?` 요청 vs `!` 초대** 아이콘/음성 말풍선(중복 제거 & 우선순위 타이머 가드).

---

## 12. AI 자가 검증 · 감각/재미 텔레메트리 · 시간 여행 디버깅 (`ADR-011`)

AI가 에러 유무 확인을 넘어 **로직 원인 추적 · 모션/이펙트 타이밍 · 손맛/감각 · 재미/페이싱**까지 스스로 판독하고 빠르게 수정할 수 있도록, 아래 4대 관측 장치를 Phase 0-B ~ Phase 2부터 조기 내장합니다.

### 12.1 Black-Box `FlightRecorder` & `replay-debug` 시간 여행 Diff
- **구조화 인과 링버퍼 (`sim_world`):** 무차별 텍스트 로그 스팸 대신 최근 `N`초(기본 `600 ticks = 10s`) 동안의 **`InputFrame` + 컴포넌트 상태 전이 + 물리 충돌 + NPC 의사결정 내역(선택 행동 점수 vs 2순위 탈락 이유)**을 압축 링버퍼로 유지합니다.
- **자동 최소 재현 번들 & 1틱 되감기 (`engine_cli replay-debug`):** 워치독 위반/패닉/AI 쿼리 시 직전 `WorldSnapshot` + 이후 `InputFrame` 시퀀스를 자동 덤프합니다. AI는 `replay-debug --ticks 410..425 --diff-entity 3`처럼 원하는 구간을 되감아 1틱 단위 상태 변화(Diff)를 정확히 조회합니다.

### 12.2 `TemporalFilmstrip` & 2D 시맨틱 오버레이 (`engine_render::capture`)
- **시간축 연속 타일 PNG (`capture-filmstrip`):** 멀티모달 AI는 실시간 60fps 영상을 볼 수 없으므로, 공격·점프·피격 등 `1~2초` 이벤트의 핵심 시점(예: `입력 직후 → 선딜 → 히트 프레임 → 히트스톱/VFX → 넉백 → 복귀`)을 **`3×4` 격자 타일 PNG 1장**으로 합성합니다. 각 타일에는 `Tick / 입력 / 속도 벡터 / 히트박스 캡슐 / 카메라 FOV`를 스탬프합니다.
- **2D 스크린 바운딩 박스 역매핑 JSON & 디버그 AOV:** 캡처 PNG와 함께 화면 내 오브젝트의 **`픽셀 좌표(x,y,w,h) ↔ EntityId / AssetGuid`** 매핑 JSON 및 콜리전·NavGrid·LOD·오버드로우 AOV 뷰를 제공하여, AI가 이미지 속 문제 오브젝트의 정확한 ID를 즉시 특정합니다.

### 12.3 감각(Game Feel) 정량 텔레메트리 (`ImpactSyncReport` & `LocomotionFeelReport`)
- **다중 감각 타격 동기화 (`ImpactSyncReport`):** 히트 판정 틱 대비 ① 히트스톱 정지, ② 타격음 트랜지언트 피크, ③ 타격 VFX 생성, ④ 카메라 임펄스/넉백 개시가 **`±1~2프레임(16~33ms)` 이내에 동기화**되었는지 자동 검증합니다.
- **조작 응답성 & 모션 품질 (`LocomotionFeelReport`):** 입력→첫 속도 변화 지연 틱, 코요테 타임/선입력 버퍼 작동 여부, 가감속 저크 곡선, 루트 이동 대비 발 본 지면 미끄러짐(**`foot_skate_cm_per_sec`**), 카메라 급회전 각속도 스파이크(튕김/멀미 위험)를 JSON 지표로 추출합니다.

### 12.4 페르소나 자가 플레이 봇 & 재미/불합리함 프록시 (`FunProxyReport`)
- **노-치트 페르소나 봇 (`sim_kits::playtest_eval`):** 실제 센서/시야와 `InputFrame`만 소비하는 4종 봇(`Novice`, `Aggressive`, `Explorer`, `Optimizer`)이 스테이지를 자율 주행·전투 완주합니다.
- **재미/페이싱/짜증 정량 지표:**
  1. **전술 다양성 엔트로피 (`Action Entropy`):** 단일 행동/무기가 `80%` 이상 지배하면 *단조로운 최적해(Dominant Strategy)* 경고
  2. **긴장-이완 페이싱 파형 (`Tension Wave`):** 시간축 위협 밀도·HP 위기·보상 간격이 평탄(지루함)하거나 연속 포화(피로함)인지 검사
  3. **불합리함 검출 (`Frustration Detector`):** 시야 밖 기습 피격 비율(`offscreen_hit_rate`), 연속 스턴락 시간, 길 헤맴/제자리 왕복 비율, 사건 없는 빈 이동 구간(`dead_walk_sec`) 자동 리포트.

---

## 13. 에셋 레이어 오버레이 (`ADR-012`)

`StoneAge`/`RustEngine3D`의 복사 기반 동기화 대신, 엔진과 게임 프로젝트가 각자의 소스와 산출물을 독립 소유한 채 **논리 경로 오버레이 마운트**로 결합하는 구조입니다.

| 항목 | `StoneAge` / `RustEngine3D` 방식 | `ubuntunux-engine` (`ADR-012`) |
| :--- | :--- | :--- |
| 엔진 리소스 반영 | `RustEngine3D/engine_resources` → `resources/engine_resources` 실제 파일 복사(410개 git 추적) | **무복사 마운트.** `AssetLayerStack`이 `[game, engine]` 순서로 `LocalFsProvider`에 등록 |
| 변경 감지 | `mtime` 비교 | `BLAKE3` 내용 해시(`asset_db` · `AutoCookWatcher::start_mounted`) |
| 쿠킹 / 빌드 순서 | 런타임 시작 시 일부 엔진→게임 순 쿠킹(`deploy`에서 엔진 텍스처 분기 누락 위험, `HashMap` 셰이더 순서) | Layer 3 파이프라인과 `BTreeMap` 기반 결정론 스캔으로 레이어별 독립 산출물 유지 |
| 덮어쓰기 정책 | 동일 상대 경로 조용히 덮어쓰기 | `allowed_overrides` 허용 목록 외 덮어쓰기는 **예상치 못한 덮어쓰기**로 검출(`--strict` 실패) |
| 배포 패키징 | `resources/` 전체 zip | `PakBuilder::build_from_vfs`가 레이어 VFS를 읽어 단일 `UBPK`로 병합 |
| Blender 익스포트 | 폴더만 분리 | `blender_addon_v2/asset_layer.py`가 `.blend` 상위 `asset_layer.json`을 찾아 소유 레이어 마운트 내부로만 익스포트 제한 |

- **매니페스트(`asset_layer.json`):** `schema_version = 1`, `layer_id`, `kind`(`"engine" | "game"`), `mounts`(`prefix → dir`), `source_dir`, `parents`, `allowed_overrides`. `core_schema::AssetLayerManifest`가 순수 데이터 검증(순환·중복 ID·깊이 `> 8`·`engine → game` 상속 금지)을 정의하고 Python(`blender_addon_v2/asset_layer.py`)과 동일 규칙을 공유합니다.
- **배포 평탄화 & 사전 컴파일 SPIR-V (`deploy.py`):** 배포 시점에는 호스트 게임의 `deploy.py`가 `load_layer_stack(".")`로 `assets`/`game_data` 마운트를 단일 디렉터리로 평탄화(허용되지 않은 덮어쓰기 즉시 실패)하고, `gh_cli export-shaders`로 사전 컴파일된 `shaders/spirv/static_pbr.{vert,frag}.{spv,reflect.json}`를 동봉하여 런타임 `slangc` 의존 없이 결정론 `.zip` 아카이브로 배포합니다. 게임 런타임은 `--spirv-dir` → `./shaders/spirv/` → 개발용 `slangc` 폴백 순으로 셰이더를 해석합니다.

---

## 14. 폐루프 프로시저럴 오디오 파이프라인 (`ADR-013`)

`StoneAge`의 `scripts/audio/` 폐루프 음향 품질 파이프라인을 엔진 공통 도구(`tools/audio/`)와 `engine_pipeline::cook_audio`로 일반화했습니다.

- **단계별 역할 분리:**
  1. **Stage 0 (`supercollider-mcp`):** 실시간 오디션 및 프로토타이핑 전용. 최종 산출물의 단일 진실 원천은 항상 버전 관리되는 `.scd` NRT 레시피입니다.
  2. **Stage 1 (`SC NRT`):** `SC_OUT_WAV` 및 선택적 `SC_PARAMS_JSON`(`parseYAML`) 환경 변수 계약으로 32-bit float WAV를 렌더링합니다. 모든 `var` 선언은 블록 상단에 배치하고, 고유 `oscFilePath: outPath ++ ".osc"`를 `action:`에서 삭제하며, `LeakDC.ar` 및 `0.exit`로 종료합니다.
  3. **Stage 2 (`Python Acoustic Critic`):** `tools/audio/dsp_core.py`가 클리핑, DC 오프셋, 무음, 대역 밸런스, `metallic_ringing` 톤 스파이크 등을 카테고리(`ambient`/`creature`/`vocal`/`sfx`/`ui`)별 기준으로 정량 판정합니다.
  4. **Stage 3 (`.scd` 전용 근본 수정):** Stage 2 실패 시 후처리 필터나 억지 마스킹 대신 `.scd` 합성 레시피 자체를 수정해 재렌더링합니다. (`--allow-tonal` 예외는 `vocal`/`ui` 카테고리에만 허용하며, 3D 원샷 SFX는 드라이(dry) 출력을 유지합니다.)
  5. **Stage 4a (`Python polish_audio`):** LUFS 게인 조정을 포함하지 않는 레벨 보존형 폴리싱(`is_loop`, 크로스페이드, 공간감 옵션, 피크 실링 `-1.0 dB`).
  6. **Rust `engine_pipeline::cook_audio`:** 다중 레이어 믹싱, 최종 LUFS 정규화, OGG Vorbis 인코딩, 런타임 `.bank` JSON 메타데이터 생성을 결정론적으로 수행합니다(`HybridAudioBankSpec.category`, `AudioLayerSpec.params` 선택 필드 지원).
  7. **Stage 4b (사후 코덱 감사 & 원자적 커밋):** 인코딩된 최종 `.ogg`에 대해 `dsp_core` / `audit_audio.py` 감사를 재수행하고, 통과한 경우에만 대상 레이어의 `assets/audio/` 경로에 원자적으로 교체합니다.
- **논리 경로 불변:** 기존 `assets/...`, `game_data/...`, `shaders/...` 경로와 `AssetGuid`를 그대로 유지하며, 엔진 기본 에셋은 `assets/<domain>/engine/...` 네임스페이스를 사용합니다.
- **레이어 스캔 & 감시:** `engine_pipeline::asset_db::scan_layered_mounts`가 우선순위 순서로 병합하고 `layer:<id>` 태그 및 크로스-레이어 의존성 별칭을 해석합니다. `engine_cli atlas` / `studio` / `asset-layers` 및 `gh_cli validate-campaign`이 동일 스캐너를 공유하며, `AutoCookWatcher::start_mounted`가 마운트 접두사별 라이브 핫리로드를 지원합니다.

---

## 15. 범용 프레임워크 경계 & 프로덕션 런타임 파이프라인 (`ADR-014`)

게임 제작 돌입 시 엔진이 특정 장르나 단일 게임 코드에 종속되지 않도록 **3계층 엄격 분리**, **Layer 1 결정론 스켈레탈 애니메이션**, **분리형 공유 `.gltf` 애니메이션 익스포트**, **런타임 `.scene`/`.model` 데이터 로더**를 표준으로 확정합니다.

1. **3계층 엄격 분리 (Zero Game-Specific Leakage):**
   - **엔진 코어 (`ubuntunux_asset_manager`, `engine_render`, `engine_runtime`):** 장르 불변 100%. G-Buffer/Indirect/Bindless 렌더러, `VirtualAssetIo`, `cpal`/`gilrs` 디바이스, 런타임 `.scene`/`.model`/`.matinst` 로더, 인게임 콘솔(`EngineCommand` 직결), 세이브/옵션 IO 어댑터.
   - **범용 게임플레이 프레임워크 (`sim_world`, `sim_kits`, GPU/IO 0%):** `anim`(결정론 스켈레탈 애니), `spatial`/`physics`(SAH BVH·복합 셰이프·관절 제한 래그돌), `motor`(Kinematic 컨트롤러·`CameraRig`), `hit_query`(3D 본-캡슐 스윕·`HitFilterSet`), `action`(선입력 버퍼·`Startup/Active/Recovery` 타임라인·`StatModifierStack`), `navigation`(`NavAgent`/`FlowField`/`Boids`), `tactical_ai`(데이터 드리븐 FSM·응답 곡선), `spawn_director`, `scenario_coop`, `ui_core`/`l10n`.
   - **이식 금지(게임 전용 로직):** `StoneAge`의 라이프심/종족 하드코딩(`fishing`, `coop_actions` 애정/생활, `cave_mural`, `koa_charm`, `living_home`, 크래프트 `recipes`, `wardrobe`, `actions_social/routine`, `bubbles`, 수영/젖음/추위, `RaptorLeap`/`BullCharge`, `game_scenarios/*`, 바이옴 앰비언스 존)은 엔진에 이식하지 않으며, 기존 `sim_kits::agent_ai::utility::evaluate_wardrobe_gift` 잔재도 Phase 9-A에서 제거합니다. `GoldenHammer` 고유 규칙(강인도·패리·콤보 공식·보스 패턴·캠페인 딜레마)은 호스트 `gh_domain`에만 배치합니다.
2. **Layer 1 고정 틱 결정론 스켈레탈 애니메이션 권위 (`sim_kits::anim`):**
   - 포즈 평가·크로스페이드·1D/2D 블렌드·상/하체 본 마스크·루트모션 델타 추출·2-Bone 발/에임 IK·제네릭 태그 `AnimNotify`·동적 무기 소켓 행렬은 **Layer 1(`60 Hz` 고정 틱)**에서 계산합니다.
   - Layer 2(`engine_render`)는 보간된 `skin_matrices` 및 `prev_skin_matrices`만 소비해 GPU 스키닝과 `SceneVelocity` 모션 벡터를 기록하므로, 헤드리스 서버/리플레이와 화면 렌더링이 바이트 단위로 일치합니다.
3. **Blender 이중 모드 `.gltf` 애니메이션 & 실제 계층 익스포트 (`blender_addon_v2`):**
   - **기본 워크플로우(분리형 공유/리타게팅):** 캐릭터 메쉬/리그 `.gltf`(MikkTSpace 탄젠트 포함)와 Action/NLA 애니메이션 클립 `.gltf` + 타임라인 이벤트 마커 JSON을 분리 익스포트하여 다수 캐릭터 간 클립 공유 및 rest-delta 리타게팅을 지원합니다.
   - **겸용 워크플로우(단일 파일 내장형):** 단순 프롭/단일 보스용 단일 `.gltf`(메쉬+스켈레톤+Action 내장)도 동일 로더가 수용합니다.
   - **실제 계층 추출:** 자식 콜라이더(`UCX_*/UBX_*/USP_*/UCP_*` + `_camera_collision`), 본 소켓 Empty, 씬 TRS 트랜스폼/라이트/스폰, `.fx`, `.scenario`를 Blender 원본 계층에서 직접 추출합니다(`LayerExportContext` 소유 레이어 격리 유지, `ubuntunux_asset_manager` 스키마 **Additive-Only** 준수).
4. **런타임 데이터 로더 (`engine_runtime::scene_loader`):**
   - `.scene`(+ `.hfield`), `.model`, `.matinst`, `.fx`, `.scenario`를 `VirtualAssetIo`로 읽어 `SimWorld`·`PhysicsWorld`·`VkRenderer`에 즉시 인스턴스화하며, 코드에 메쉬/텍스처/좌표를 하드코딩하지 않고 `AutoCookWatcher`로 실시간 핫리로드합니다.
5. **`StoneAge Ultra` 실시간 통합 렌더러 패리티 (`FullGraphicsRuntime` + `engine_render::ultra_showcase`, `v2.6`):**
   - `FullGraphicsRuntime`(`full_gfx_{types,config,setup,ultra_setup,ultra_stages,frame_prep,gbuffer,history,record,record_env,upload,present,runtime}.rs`, 전 파일 `≤ 600 LOC`)이 `StoneAge` `RenderQualityLevel::Ultra` 최상위 옵션과 1:1 패리티로 다음 서브시스템을 동시 구동합니다: ① 6종 G-Buffer 아키타입(`Standard`/`Skinned`/`CharacterFace`/`FoliageWind`/`LandscapeCDLOD`/`Triplanar`), 정적/스키닝 정점 속성 정합으로 VVL `WARNING-Shader-OutputNotConsumed` 0건 ② 2-Pass `Hi-Z` 오클루전 컬링(`hiz_culler_ultra.rs`, 정적 `cull_set_pass1`/`pass2` 디스크립터) ③ 4-Cascade PCSS `CSM` + 8-Light `DPSM` + 접촉 그림자(`shadow_pass.rs`, `shadow_pass_pipe.rs`) ④ `16×9×24` 3D Clustered 라이팅(`cluster_lights.rs`) ⑤ 5-Mip Split-Sum GGX IBL + `256×256` BRDF LUT(`ibl_probe_ultra.rs`) ⑥ `N=256` 2D Stockham IFFT 바다(`ocean_pass.rs`, `ocean_record.rs`, `ocean_water_pipe.rs`) + Beer-Lambert 굴절/코스틱스(`water_surface_ultra.slang`, 기존 Phase 7-D `water_surface.slang` 호환 유지) ⑦ Multi-Scatter 대기 + 3D 구름 노이즈 + `160×90×64` CSM 그림자 시간축 Froxel 안개 ⑧ 시간축 SSR/SSGI(`ssr_trace_ultra.comp`, `ssgi_trace_ultra.comp`), 8종 LUT 프리셋(`tonemap_grade.comp`, 단일 sRGB 감마 인코딩), 15종 라이브 `1.0x` AOV 뷰(`ultra_aov_view.comp`).
   - `engine_render::ultra_showcase`는 외부 에셋 복사 없이 순수 절차적 메쉬/PBR 텍스처/6종 카메라 프리셋을 생성하여 게임 로직 0% 상태에서 전 렌더링 서브시스템을 검증·시각화합니다.
