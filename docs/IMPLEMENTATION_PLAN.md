# ubuntunux-engine 상세 구현 계획서

본 문서는 [ARCHITECTURE.md](ARCHITECTURE.md)에 정의된 설계를 **Tracer Bullet(얇은 수직 관통) + Always-Green 1모듈 단위 이식** 전략으로 구현하기 위한 단계별 실행 계획과 자동화 완료 검증 게이트(Exit Gate)를 정의합니다.

---

## 1. 구현 전략 및 협업 방식

- **항상 초록불(Always-Green):** 매 커밋/단계마다 `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`가 통과해야 합니다.
- **얇은 수직 관통 우선:** 거대한 추상화를 미리 쌓지 않고, Layer 0 → Layer 1 → Layer 2(Offscreen) → Layer 3(CLI)까지 끝까지 관통하는 최소 실행선을 먼저 세웁니다.
- **AI 주도 구현 + 마일스톤 브리핑 (ADR-005):** AI 에이전트가 구현과 자동 검증을 주도하고, 각 단계 완료 시 핵심 계약·불변식·검증 결과를 브리핑하여 사용자가 아키텍처를 리뷰·승인합니다.
- **작업 완료 게이트 (검증 → 플레이 테스트 → 커밋 로그 작성):** 모든 작업 요청은 종료 전 [`AGENTS.md`](../AGENTS.md)의 4단계 완료 게이트(① 의도 대조 & `fmt`/`clippy`/`test`, ② 단계별 실행/플레이 테스트, ③ 구조화된 로컬 `git commit` 작성, ④ 마일스톤 브리핑)를 통과해야 합니다.
- **업스트림 재분석 우선 원칙 (Pre-Port Upstream Re-Audit):** `RustEngine3D` 및 `StoneAge`에서 기능/모듈을 옮겨오는 각 Phase·작업 시작 전, 반드시 최신 업스트림 커밋과 대상 파일을 읽기 전용으로 재분석하고 [`ARCHITECTURE.md`](ARCHITECTURE.md) 및 본 문서를 먼저 갱신합니다. (`2026-12-27` 기준선: `RustEngine3D @ aa6dab0`, `StoneAge @ 3b7015cf`)

### Core MVP 5대 축 (최소 실행 가능 엔진 기준)

차기작 프로토타입을 가장 빠르게 올리기 위한 필수 5대 축입니다. 고급 렌더링(`FFT Ocean`, `Atmosphere`, `DPSM`, `PostFX`), 고급 AI(`UtilityBrain`, `Storylet`), 웹 마이크로 UI는 이 5대 축이 완성된 뒤 레고 블록처럼 순차 장착합니다.

1. 무전역 커널 (`core_ids`, `core_math`, `core_schema`, `sim_world`) — **Phase 0-A**
2. 헤드리스 Vulkan 1.3 + Slang 오프스크린 렌더러 (`pipeline_cook_shd`, `engine_rhi`, `engine_rhi_vk`) — **Phase 0-B**
3. 최소 에셋 쿠커 & 역참조 그래프 (`pipeline_asset_db`, `pipeline_cook_tex`) — **Phase 1**
4. CPU 공간·네비게이션·이동 (`kit_spatial`, `kit_navigation`, `kit_motor`, 동적 물리/래그돌 필요 시 `kit_physics`(`rapier3d`) 조기 확장) — **Phase 2**
5. 라이브 제어·핫리로드 소켓 (`engine_bridge`) — **Phase 5 최소판**

---

## 2. 전체 로드맵 개요

```mermaid
flowchart LR
    P0A["Phase 0-A: Pure Kernel & CLI (진행/완료)"] --> P0B["Phase 0-B: Slang & Vulkan Offscreen Tracer"]
    P0B --> P1["Phase 1: MCP Asset Factory"]
    P1 --> P2["Phase 2: Pure CPU Spatial & Gameplay Kits"]
    P1 --> P3["Phase 3: RenderGraph & Slang Features"]
    P2 --> P4["Phase 4: Blender v2 & Audio Loop"]
    P3 --> P4
    P4 --> P5["Phase 5: Runtime Shell, UI, Audio & Bridge"]
    P5 --> P6["Phase 6: studio_web & game_next_domain"]
```

---

## 3. 단계별 상세 구현 및 완료 검증 게이트

### Phase 0-A: Pure Kernel, Deterministic `SimWorld` & CLI Spine *(현재 단계)*

- **목표:** GPU·윈도우·오디오·IO 의존성이 전혀 없는 Layer 0/1 커널과 `engine_cli` 뼈대를 세우고, 결정론적 시뮬레이션·스냅샷·드라이런·JSON Schema 덤프·`StoneAge/resources` 읽기 전용 스캔을 검증합니다.
- **대상 크레이트:**
  - `crates/core_ids`: `Handle<T>`, `HandleAllocator<T>`, `HandleArena<V>`, `AssetGuid` (128-bit BLAKE3 hex)
  - `crates/core_math`: LH Y-Up, intrinsic Y-Z-X Euler, Reversed-Z Vulkan 카메라, glTF RH→LH 변환, `Transform`, `Aabb`/`Obb`, `SeededRng`(SplitMix64 + Xoshiro256**)
  - `crates/core_schema`: `Diagnostic`, `EngineCommand`, `CommandReceipt`, `EngineQuery`, `QueryResponse`, `TuningParamDescriptor`/`TuningStore`, `RenderFramePacket`, `dump_all_schemas()`
  - `crates/sim_world`: `hecs` + `slotmap` 기반 `EntityTable`, `BTreeMap` 기반 `ComponentRegistry`, `SimWorld`(`Clone`, `step`, `snapshot`/`restore`, `dry_run`, `BLAKE3` `state_hash`, `extract_render_packet`)
  - `crates/engine_cli`: `dump-schemas`, `headless-sim`, `inspect-fixtures`
- **완료 검증 게이트 (Exit Gate):**
  - `cargo fmt --all -- --check` 통과
  - `cargo clippy --workspace --all-targets -- -D warnings` 통과 (`unsafe_code = "forbid"`, Layer 0/1 시계 금지)
  - `cargo test --workspace` 전체 통과
  - 모든 `.rs` 파일 `≤ 600`줄 유지
  - `engine_cli dump-schemas`가 유효한 JSON Schema 번들을 출력
  - `engine_cli headless-sim --actors 50 --ticks 10000 --verify-determinism`에서 쌍둥이 실행·스냅샷/롤백·드라이런 격리 검증 `"determinism_verified": true`
  - `engine_cli inspect-fixtures --resources-dir /mnt/Workspace/StoneAge/resources`가 읽기 전용으로 실제 리소스 통계를 출력하고 `StoneAge` git 워킹트리가 변경되지 않음

---

### Phase 0-B: Slang 툴체인 & 헤드리스 Vulkan 1.3 오프스크린 수직 관통

- **목표:** 스왑체인/창 없이 `StoneAge`의 실제 정적 `.gltf` 메쉬 1개와 `.dds` 텍스처 1장을 Slang 셰이더와 Vulkan 1.3(`DynamicRendering` + `Synchronization2`)으로 오프스크린 렌더링하여 PNG와 GPU 타임스탬프 JSON을 뽑습니다.
- **작업 목록:**
  1. **Slang 툴체인 세팅 (`ADR-002`):** 공식 `slangc` 릴리스 바이너리 고정 설치 및 버전 검증 체크(`SLANGC` 환경 변수 / `PATH`) 문서화.
  2. **`crates/pipeline_cook_shd` (최소판):** `*.slang` → `slangc` → `.spirv` 컴파일 + `spirq` SPIR-V 리플렉션(PushConstant `≤ 128B`, `mat3` 16B 정렬, 바인딩 테이블 추출).
  3. **`shaders/` (최소판):** `common/camera.slang`, `passes/static_pbr.slang`.
  4. **`crates/engine_rhi` & `crates/engine_rhi_vk` (최소판):** Swapchain 없는 헤드리스 Vulkan 1.3 인스턴스/디바이스 초기화(RTX 4080 SUPER 등 Discrete GPU 우선 선택 + `VK_LAYER_KHRONOS_validation` 활성), `DynamicRendering` + `Synchronization2` 단일 컬러/뎁스 오프스크린 타겟, `GpuProfiler` 타임스탬프 쿼리, PNG readback.
  5. **`engine_cli offscreen-shot`:** `SimWorld` → `RenderFramePacket` → `engine_rhi_vk` 연결 및 PNG + `telemetry.json` 출력.
- **완료 검증 게이트 (Exit Gate):**
  - `engine_cli offscreen-shot`이 `StoneAge` 실제 `.gltf` + `.dds` 1종을 1초 이내에 정상 PNG와 `gpu_ms`가 담긴 `telemetry.json`으로 출력
  - Vulkan Validation Layer(VVL) 에러 및 경고 **0건**

---

### Phase 1: MCP 리소스 팩토리 & 정적 검증 파이프라인

- **목표:** 본격적인 대량 이식 전에 에셋 지식 그래프·쿠커·MCP 서버를 먼저 개통해 이후 모든 에셋을 자동 검증합니다.
- **작업 목록:**
  1. `crates/pipeline_asset_db`: `BLAKE3` 기반 `asset_manifest.json` 빌더, 태그 카탈로그(`pack:*`, `kind:*`, `category:*`, `biome:*`, `trait:*` + 실측 치수/삼각형/본/콜리전/VRAM 자동 기록), 다단계 역참조 DAG, `--impact` 드라이런 및 롤백.
  2. `crates/pipeline_cook_tex`: `texture_cooker.rs` 이식 + PBR 알베도/노멀 물리 범위 감사기 + `ORM` 채널 패커(`*.pack.json`) + `BC7`/`BC5`/`BC4`/`RGBA8` DDS 쿠킹 + VRAM 전/후 리포트.
  3. `crates/pipeline_cook_audio`: WAV/OGG 디코더 + 음향 텔레메트리(`integrated_lufs`, `true_peak_dbtp`, `crest_factor_db`, `dc_offset`, 3대역 에너지 비율, 루프 Zero-Crossing 클릭 오차) + 버스별 라우드니스 정규화/리미팅/Ogg·Opus 인코딩 + 타입 안전 `.bank` 검증.
  4. `crates/pipeline_cook_shd` (완성판): Slang 모듈 의존성 캐시, 전 셰이더 레이아웃 리플렉션 JSON 덤프, Rust 구조체 정합성 검사.
  5. `engine_cli mcp-asset`: stdio MCP 프로토콜로 `asset.search`, `asset.impact_dry_run`, `asset.rollback`, `texture.inspect_and_cook`, `audio.analyze_and_cook`, `shader.verify` 노출.
- **완료 검증 게이트 (Exit Gate):**
  - `StoneAge/resources/` 전체 에셋 스캔·역참조 쿼리·셰이더 리플렉션이 1초대 완료
  - MCP 도구 호출만으로 샘플 텍스처 쿠킹 및 루프 음원의 LUFS/클릭 노이즈 JSON 리포트 수신 성공

---

### Phase 2: 순수 CPU 공간 & 범용 게임플레이 키트 (GPU 0% 트랙)

- **목표:** GPU 없이 지형·충돌·길찾기·캐릭터 이동·자율 AI·시나리오가 초당 수만 틱으로 결정론적 실행되게 이식합니다.
- **작업 목록:**
  1. `crates/pipeline_cook_3d` (지형 사이드카) + `crates/kit_spatial`: `.gltf` 지형 → CPU 이중선형 LOD0 `.hfield` 베이킹, `CollisionBVH`, `_camera_collision` 레이어 마스크, AABB/OBB/Raycast.
  2. `crates/kit_physics` (`rapier3d` 브릿지): 회전 복합 콜리전, 레이어 마스크, 본-캡슐 히트박스, 속도 게이트 CCD 및 완만한 경사 구름 저항(던진/동적 아이템), 제로-할당 더블버퍼 래그돌 솔버(적응형 이터레이션, CoM 토크/채찍질/바운스, 동결 재동기화 스킵, 분리된 IK 팔로워 잠금).
  3. `crates/kit_navigation`: `NavGrid`, dirty-rect `NavBaker`, A* + LOS, `NavAgent`, 고립 구역(`NAV_ISLAND_DETECTED`) 진단기.
  4. `crates/kit_motor`: 지상·경사·점프·수영 이동 물리 및 스프링 암 카메라 충돌(`_camera_collision` + 동굴 천장 클램프).
  5. `crates/kit_agent_ai`: `UtilityBrain`(스코어러·퍼셉션·시선·자기관찰 피드백 루프·자발적 거절), `NpcMind`(기억·목표·오프맵 시뮬), `Neural`, `StoryletDirector` 안무 조율 프레임워크 추출.
  6. `crates/kit_scenario` & `crates/kit_coop`: 타임라인·트랙·`ControlMode` 격리 및 다자간 동기화 액션 상태 머신.
- **완료 검증 게이트 (Exit Gate):**
  - `cargo test --workspace` (GPU 0%)에서 NPC 50명 × 100,000틱 결정론적 시뮬레이션(길찾기 + UtilityBrain + Storylet)이 동일 시드에서 바이트 단위 동일 `BLAKE3` 해시를 출력하고 수 초 내 종료

---

### Phase 3: 선언적 RenderGraph & Slang 렌더링 피처 순차 이식

- **목표:** `RenderGraph`와 Bindless RHI 위에 검증된 그래픽스 피처를 Slang으로 순차 이식하며, 매 피처마다 오프스크린 골든 PNG 회귀 테스트를 잠급니다.
- **작업 목록:**
  1. `crates/engine_render` 코어: 패스 Read/Write 선언 → 자동 `Synchronization2` 배리어 컴파일러, Transient RT 풀, 리플렉션 파이프라인 캐시, Bindless 텍스처 테이블.
  2. 피처 1 — PBR Static, 65-bone Skinned Animation & Master-Pose (`gltf` 로더 + 상/하체 레이어 블렌딩 + rest-delta 사전 계산 비율 보존 리타게팅 + **마스터 포즈 스켈레탈 동기화/동적 본 소켓** + 후방 반구 본 에임 감쇠 + 분리형 얼굴 아틀라스).
  3. 피처 2 — 자연 지형 & 식생 (`Landscape`, `Grass`, `Triplanar` 승격 이식).
  4. 피처 3 — 그림자 & 대기 (CSM/DPSM 그림자, `Precomputed Atmosphere`, 구름, 하프해상도 리졸브, 황혼/야간 노출 밸런스).
  5. 피처 4 — 바다 & 캐릭터/VFX/온디맨드 RT/후처리 (`FFT Ocean` + 빗방울 파문, `Character Face`, `Stylized FX`, Unlit Emissive 포워드 패스(`_emissive_intensity`/`_emissive_color`), **온디맨드 오프스크린 타겟(`DynamicSurfacePass` / `CaveMural` 1-패스 스탬프 재구성)**, **16-bit 픽셀아트 후처리 옵션(외곽선·디더링)**, Reverse-Z DoF/God-rays/자동 노출/톤매핑).
- **완료 검증 게이트 (Exit Gate):**
  - `StoneAge` 대표 씬(숲/해변/캐릭터 포함) `offscreen-shot` 실행 시 전 패스 GPU 타이밍 JSON 자동 수집
  - 골든 이미지 대비 SSIM 회귀 테스트 자동 통과 및 VVL 에러 0건

---

### Phase 4: Blender Addon v2 & SuperCollider MCP 제작 루프 결합

- **목표:** 외부 저작 MCP(`blender-mcp`, `supercollider-mcp`) 산출물이 사람 손 없이 검증·쿠킹·프리뷰까지 직결되게 합니다.
- **작업 목록:**
  1. `blender_addon_v2/`: `re3d.inspect_blend_health`, `re3d.validate_humanoid_rig`, `re3d.place_scene_instances_constrained`, `re3d.safe_export_incremental`(CPU `.hfield`, **회전 복합 콜리전 + 레이어 마스크 + `_camera_collision`**, **동적 본 소켓 및 모듈러 메쉬 분리 검증** 포함) 고수준 API.
  2. `asset.preview_turntable`: Blender 익스포트 → 쿠킹 → 엔진 오프스크린 전/후/좌/우 4분할 PNG + 폴리곤/드로우콜 JSON 자동 반환.
  3. `supercollider-mcp` 합성 출력 + `.sc_recipe.json` → `pipeline_cook_audio` 원스톱 검증/쿠킹/`.bank` 등록 파이프라인.
- **완료 검증 게이트 (Exit Gate):**
  - `blender-mcp` 제약 기반 프롭 배치 + 익스포트 → 턴어라운드 캡처 자가 검증 성공
  - `supercollider-mcp` 루프 환경음 생성 → `audio.analyze_and_cook` 통과 → `.bank` 무인 빌드 성공

---

### Phase 5: 인터랙티브 런타임 · `SlotMap` UI · 순수 Rust 오디오 · 라이브 `engine_bridge`

- **목표:** 플레이 가능한 윈도우·입력·오디오·UI 계층과 무중단 라이브 핫리로드 MCP 브릿지를 통합합니다.
- **작업 목록:**
  1. `crates/kit_ui_core` + `DynamicFontAtlas`: `SlotMap<WidgetId, WidgetNode>` 2-Pass 레이아웃, **둥근 부모 렌더 영역 마스크 보존**, 3/9-Slice, 게임패드/마우스 포커스, `query.ui_tree` JSON 덤프, **`swash` 기반 한글 TTF 자동 감지 및 4× 슈퍼샘플 팽창/S-커브 LUT**.
  2. `crates/engine_platform`: `winit` Swapchain Present 노드(최소화/리사이즈 안전 복구, **커서 그랩 해제 훅**), 멀티 게임패드 리바인딩, Anti-Popin 비동기 에셋 스트리머.
  3. `crates/engine_audio`: `kira`/`cpal` 기반 3D 공간 오디오 런타임, **공간 인스턴스 업데이터**, 버스 라우팅, 스트리밍, 타입 안전 `.bank` 로더(`ADR-003`).
  4. `crates/engine_bridge` & `engine_cli`: 로컬 소켓/WebSocket/MCP 라이브 제어 서버, `.dds`/`.mesh`/`.matinst`/`.bank`/`.spirv`/`.data` 무중단 핫리로드, **실입력 플레이테스트 자동화·폴리싱 워치독·스왑체인 PNG 캡처·노-치트 시나리오 러너**.
- **완료 검증 게이트 (Exit Gate):**
  - 실행 중인 게임에 외부 MCP 명령만으로 캐릭터 스폰, 시간대/날씨 변경, 머티리얼/오디오 핫리로드, 현재 프레임 캡처 및 UI 오버플로우 검사가 크래시/VVL 경고 없이 동작

---

### Phase 6: `studio_web` 마이크로 스튜디오 & `game_next_domain`

- **목표:** 감각 영역(타격감, 카메라, 색감, 사운드 밸런스, AI 성격 가중치) 실시간 튜닝 보드를 연결하고 차기작 고유 도메인에 착수합니다.
- **작업 목록:**
  1. `studio_web/`: `engine_bridge` WebSocket + 자동 생성 JSON Schema 기반 슬라이더·커브 에디터, A/B 프리셋 보드, 에셋 의존성 그래프 뷰어.
  2. `crates/game_next_domain` & `crates/game_next_app`: 차기작 아이템·경제·전투/생활 규칙·전용 `UtilityBrain` 액션 및 1,000회 병렬 헤드리스 밸런스 시뮬레이션 테스트.
- **완료 검증 게이트 (Exit Gate):**
  - 차기작 첫 버티컬 슬라이스가 인터랙티브 60~120fps 실행, 1,000회 병렬 밸런스 리포트, MCP 에셋 추가 및 골든 프레임 회귀 검증 전 루프 통과
