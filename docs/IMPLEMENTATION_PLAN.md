# ubuntunux-engine 상세 구현 계획서 (v2.5)

본 문서는 [ARCHITECTURE.md](ARCHITECTURE.md)의 **엔진 9-크레이트(+ `game_next`) · 리소스 제작 3원화 · 웹 `Data Atlas` · `Hybrid G-Buffer Deferred + GPU-Driven Indirect + Bindless` (`ADR-002`/`ADR-008` 개정) · 런타임 플러그인/핫스왑(`ADR-009`) · 3계층 스트리밍 캐시/4-Lane 로딩/무튀김 LOD(`ADR-010`) · AI 자가 플레이/감각·재미 텔레메트리/시간 여행 디버깅(`ADR-011`) · 에셋 레이어 오버레이(`ADR-012`) · 폐루프 프로시저럴 오디오(`ADR-013`) · 범용 프레임워크 분리 & 프로덕션 런타임 파이프라인(`ADR-014`)**을 **Tracer Bullet + Always-Green** 전략으로 구현하기 위한 단계별 실행 계획과 완료 검증 게이트를 정의합니다.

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
- **업스트림 재분석 우선 원칙 (Pre-Port Upstream Re-Audit):** `RustEngine3D` 및 `StoneAge`에서 기능/모듈을 옮겨올 때마다 최신 업스트림 커밋과 대상 파일을 읽기 전용으로 재분석하고 [`ARCHITECTURE.md`](ARCHITECTURE.md) 및 본 문서를 먼저 갱신합니다. (`2026-12-28` 기준선: `RustEngine3D @ 33629d9`, `67,081 LOC` · `StoneAge @ d2b7a9ab`, `175,566 LOC`)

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
    P0A["Phase 0-A: Pure Kernel & CLI (완료)"] --> P0B["Phase 0-B: SPIR-V & Vulkan Offscreen (완료)"]
    P0B --> P1["Phase 1: Asset DB, Data Atlas & Hot-Reload (완료)"]
    P1 --> P2["Phase 2: CPU sim_kits & sim-balance (완료)"]
    P1 --> P3["Phase 3: RenderGraph Spec & Look-Dev (완료)"]
    P2 --> P4["Phase 4: blender_addon_v2 & Live-Link (완료)"]
    P3 --> P4
    P4 --> P5["Phase 5: UI Core, Audio Math & Watchdogs (완료)"]
    P5 --> P6["Phase 6: studio_web & game_next (완료)"]
    P6 --> P7["Phase 7 (A-F): Full High-End Render Pipeline & Scene Loader"]
    P7 --> P8["Phase 8 (A-C): Blender Anim, sim_kits::anim & Physics/HitQuery"]
    P8 --> P9["Phase 9 (A-C): Tactical/Action, FX/cpal/gilrs & Persistence"]
    P9 --> P10["Phase 10: Game Production Entry Gate (1v1 Sandbox)"]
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
- **세부 마일스톤 현황:**
  - **Phase 1-A (`asset_db` · 보안 VFS / 3계층 캐시 · 4-Lane 로딩 · `GoldenHammer` 캠페인 스키마): *(완료)***
    - `core_schema`: `AssetManifest`, `SignedAssetManifest`, `AssetKind`, `CacheCompression`, `AssetMetrics`, `CasChunkSpec`, `BrokenReference`, `ImpactDryRunReport`, `ManifestRollbackRecord`, `DataOnlyLimits` 및 `AssetIoError` 보안 에러 변형 추가 (엔진+게임 통합 **29개** JSON Schema 덤프)
    - `engine_pipeline::asset_db`: `rayon` + 스트리밍 `BLAKE3` 병렬 스캐너, `.dds`/`.gltf`/`.model`/`.matinst`/`.scene`/`.data`/`.json` 메타데이터·역참조 DAG(`scanner.rs` + `metadata.rs`, 모두 `≤ 600 LOC`), `ed25519-dalek` 서명·검증, `temp → rename` 원자적 롤백 스토어
    - `engine_runtime::vfs`: `LocalFsProvider`, 서명 검증 `UBPK` `PakChunkProvider`, 평면 CAS `L3DiskCache`(`LZ4`/`Zstd` 압축 상한 + 핀 보호 하이브리드 LRU/LFU), `rustls` **TLS 1.3 전용** + `ed25519` + `BLAKE3` `HttpCdnStreamCache`, `L2PriorityQueue`(속도 예측 원뿔 & Epoch 취소), `FourLaneLoader` + `AssetPlaceholderBank`(원자적 Ready 스왑)
    - `engine_cli asset-db`: `scan` / `impact` / `rollback` / `pack-pak` 서브커맨드 추가
    - **실측 검증 결과:** `StoneAge/resources` 읽기 전용 **`10,322`개 파일(`3.39 GB`)** 스캔·청크 해싱·메타데이터·Ed25519 서명 **`823.94 ms`**, DDS VRAM **`971.6 MiB`**, `power_stone_base.dds` 다단계 역참조 영향 분석(`matinst` → `model`, `699,064 B`) 성공, `ubuntunux-engine` 테스트 **40/40 통과**(`rcgen` 로컬호스트 TLS 1.3 서버·위변조/실행파일 확장자/압축폭탄 차단·LRU/핀 축출·4-Lane 스왑/취소 포함)
  - **Phase 1-B (`cook_tex` · `cook_audio` · `mcp-asset`): *(완료)***
    - `engine_pipeline::cook_tex`: PBR 알베도(`sRGB 30..243`)/노멀(`+Z` & 단위길이) 감사, `ORM` 채널 패커(`*.pack.json`), `rusty_dds` 기반 **`Mip-Tail-First` `BC7`/`BC5`/`BC4`/`BC3`/`BC1`/`RGBA8` DDS + `≤ 64×64` `.tail.dds`** 쿠킹 및 VRAM 절감 리포트 (**실측:** `256×256` BC7/BC5/ORM **`349,524 B → 87,408 B` (`74.99%` 절감)**, `.tail.dds` `5,636 B`, 경고 0건)
    - `engine_pipeline::cook_audio`: `.wav`(`hound`)/`.ogg`(`vorbis_rs`) 디코더·인코더, Foley + **실제 헤드리스 `sclang` SuperCollider `.scd` NRT 합성** 하이브리드 `.bank` 믹싱, 음향 텔레메트리(`LUFS`/`TruePeak`/`RMS`/`Crest`/`DC`/3대역/루프 Zero-Crossing), 목표 라우드니스 정규화 & 소프트 리미터 (**실측:** `hammer_impact.bank` **`-18.87 LUFS`, `-1.00 dBTP`, `DC 1.6e-10`**, Low `60.1%`/Mid `39.9%`/High `0.02%`)
    - `engine_cli mcp-asset`: stdio JSON-RPC 2.0 서버로 6종 도구(`asset.search`, `asset.impact_dry_run`, `asset.rollback`, `texture.inspect_and_cook`, `audio.analyze_and_cook`, `shader.verify`) 전수 왕복 검증 통과
  - **Phase 1-C (웹 `Data Atlas` · Auto-Cook Watcher · 라이브 핫리로드 · `capture-filmstrip`): *(완료)***
    - `tools/visualize_data.py` + `engine_cli atlas`: 단일 오프라인 정적 HTML(및 `--serve`) 4대 뷰(① 에셋/역참조 DAG, ② 캠페인 전선/보스 보상/NPC/AI 레이더/2D 스프라이트, ③ `<audio>` OGG 청음·파형·`.scd` 레시피, ④ EN/KR `l10n`/진단/`Tension Wave`/`3×4` 필름스트립) — **실측 `474 KB`, `37` 에셋, 깨진 참조 `0건`, `24` l10n 키**
    - `engine_runtime::{watcher, bridge}` + `VkRenderer::{update_texture_and_rebind, reload_shaders}`: `notify` + `BLAKE3` 중복 제거 증분 감시 및 무중단 핫리로드 (**실측 지연 `< 300 ms`**)
    - `engine_render::filmstrip` + `engine_cli capture-filmstrip` / `gh_cli capture-filmstrip`: **`3×4` (`1290×548`)** 연속 프레임 PNG(`wireframe_bbox`/`entity_id_mask`/`depth`/`lit` AOV + 5×7 HUD 스탬프), **VVL 에러 0 / 경고 0**, 시각 판독 통과
- **Phase 1 전체 완료 검증 결과 (Exit Gate 통과):**
  - `StoneAge/resources` **`10,322`개 파일(`3.40 GB`)** 병렬 `BLAKE3` 스캔 **`626.40 ms` (`0.63 s`)**, DDS VRAM **`971.6 MiB`**
  - `ubuntunux-engine` 테스트 **44/44**, `GoldenHammer` 테스트 **12/12**, 경고 0건, 모든 `.rs` 파일 **`≤ 600 LOC`**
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

### Phase 2: 순수 CPU `sim_kits` & 몬테카를로 `sim-balance` (GPU 0% 트랙) *(완료)*

- **목표:** GPU 없이 지형·물리·길찾기·이동·자율 AI·시나리오·밸런스 시뮬레이션이 초당 수만 틱으로 돌아가게 합니다.
- **완료 검증 결과 (Exit Gate 통과):**
  - **결정론적 NPC 소크 테스트 (`engine_cli npc-soak`):** `50 NPC × 100,000 틱`(시드 `20261227`) **`2,050.35 ms` (`48,772 ticks/sec`)**, 병렬/순차 `BLAKE3` 해시 바이트 단위 일치(`dcf796c8eebd668ccc34a4feee84ffafff536163d1588776c276fad282944955`, `determinism_verified: true`)
  - **`sim-balance` 몬테카를로:** 엔진 `1,000`회 **`1.38 ms`**(`win_rate 1.0`, `avg_ttk 134.6틱`), `GoldenHammer` 3개 루트 × `1,000`회(`3,000`회) **`4.67 ms`** — 초기 밸런스 결함(보상 지역 즉시 재점령·구출 NPC 무조건 사망)을 실측으로 검출·수정하여 `route_chokepoint_defense`(`win_rate 100.0%`, 생존 NPC `3/3`, 보상 `3`, 적 점령 `1.0`, 보스 TTK `328.0틱`) vs `route_blitz_breakthrough`(`98.8%`, `3/3`, 보상 `2`, 적 점령 `2.01`, TTK `408.4틱`) vs `route_full_annihilation`(`86.1%`, `1/3`, 사망 `2`, 보상 `3`, 적 점령 `2.14`, TTK `436.9틱`) 딜레마 곡선 확인
  - **`replay-debug` 시간 여행 1틱 Diff:** 엔진(`intentional_velocity_spike_repro`, `diff_count: 21`, `bug_isolated_exact_tick: true`) 및 `GoldenHammer`(`gh_injected_poise_bug_tick_10`, tick 11 `gh_combat_stats` 1틱 격리, `diff_count: 1`, `bug_isolated_exact_tick: true`)
  - **`playtest-eval` & `Data Atlas` 통합:** `ImpactSync`(`max_offset_ms: 16.67 ms`, `1틱`, `samples: 29`, `all_within_33ms: true`), `LocomotionFeel`(`latency: 1틱`, `foot_skate: 1.5 cm/s`, `camera_spike_count: 0`), 4종 `PersonaPlaytestBot`(`novice`/`aggressive`/`explorer`/`optimizer`, `entropy 1.25~2.22 bits`, `dominant_strategy_warning: false`, 진단 **0건**), `engine_cli atlas --sim-balance-json --fun-proxy-json` HTML **`81 KB`**(`37` 에셋, 깨진 참조 **0건**, `sim_balance` + `fun_proxy` 섹션 확인)
  - **정적 검증:** `ubuntunux-engine` 테스트 **48/48**, `GoldenHammer` 테스트 **13/13**, `fmt`/`clippy -D warnings` 경고 **0건**, 모든 `.rs` 파일 **`≤ 600 LOC`** (최대 `sim_world/src/world.rs` `600 LOC`)
- **작업 목록 (`sim_world` 확장 + `crates/sim_kits` 내부 모듈 + `engine_pipeline::cook_3d` 지형 사이드카):**
  0. **`Hybrid SimWorld` + `SimPlugin` / `SimSchedule` (`ADR-008`, `ADR-009`):** 고정 8페이즈 스케줄(`InputIngest → PreSimSnap → AiPerception → AiDecision → GameplayRules → MotorAndPhysics → PostSimReconcile → FrameExtract`), 시스템별 런타임 ON/OFF & CPU 타이밍, **`BehaviorRegistry` 전략 핫스왑**, 세대 캐시형 **`TuningParam<T>`**, `Typed World Resources`, `RelationTable`, **`(Tick, PlayerId, InputFrame)` 입력 버퍼**, **`Sim` vs `Cosmetic` 분리**, **`rayon` Read-Only Gather → 정렬 → 순차 Apply**, **Smart Object Affordance 태그**.
  1. `spatial`: `.gltf` 지형 → CPU 이중선형 LOD0 `.hfield`(**`Hole Mask` 동굴 구멍 지원**), `CollisionBVH`, `_camera_collision` 레이어, 대규모/비행 월드용 `ChunkCoord(i32×3) + LocalOffset(f32×3)`, **`WorldCellStreamer` (예측 원뿔 선행 스트리밍 + 물리 바닥 안전 락)**.
  2. `physics` (`rapier3d`): 회전 복합 콜리전, 레이어 마스크, 본-캡슐 히트박스(+FPS 리와인드 스냅샷 슬롯), 속도 게이트 CCD/구름 저항, 제로-할당 더블버퍼 래그돌 솔버(적응형 이터레이션, CoM 토크/채찍질/바운스, 동결 재동기화 스킵, 분리된 IK 팔로워 잠금).
  3. `navigation`: `NavGrid`, dirty-rect `NavBaker`, A* + LOS, `NavAgent`, 고립 구역(`NAV_ISLAND_DETECTED`) 진단기 + **RTS용 `FlowField`/Boids 군집 모듈 슬롯**.
  4. `motor`: **6-DoF 쿼터니언 회전 적분**, 지상·경사·점프·수영·비행(Aerodynamics 슬롯) 이동 물리, `Controller(PlayerId) ↔ Pawn` 분리 및 스프링 암 카메라 충돌(`_camera_collision` + 동굴 천장 클램프) — `BehaviorRegistry`로 런타임 전략 교체 가능.
  5. `agent_ai` (`StoneAge @ 86d8e2d7` 최신 6대 서브시스템 분리 이식, 각 파일 `≤ 600 LOC`):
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

### Phase 3: 선언적 RenderGraph · 조기 룩뎁(Look-Dev) · Slang/GLSL 피처 승격 *(완료)*

- **목표:** AI/외부 에셋을 최종 아트 디렉션 셰이딩 아래서 조기에 검수할 수 있도록 **통일 룩뎁/포스트프로세스를 앞당겨** 올리고, 나머지 검증된 렌더링 피처를 `engine_render` 위로 승격합니다.
- **완료 검증 결과 (Exit Gate 통과):**
  - **듀얼 프론트엔드 셰이더 스위트 (`cook_shd::compile_phase3_shader_suite`):** 신규 Slang/GLSL 7종 포함 총 **13개 모듈(`8` Slang + `5` GLSL)** 컴파일·`spirq` 리플렉션 통과 (최대 PushConstant **`112 B ≤ 128 B`**, 링크 진단 **0건**)
  - **선언적 `RenderGraph` & `L1VramPool` (`gpu-allocator 0.28`):** 11개 `RenderFeature` 노드, 컴파일 시간 **`22.5 µs`**, 자동 `Synchronization2` 배리어 **6건**, Transient 리소스 **11개(앨리어싱 6개)**, 기능 토글 시 `fft_ocean_rain_ripples`/`gaussian_splat_optional` 즉시 컬링, RTX 4080 SUPER `bindless_supported: true` / `ray_query_supported: true`, `L1VramPool` 서브 할당/업로드 예산/지연 해제 테스트 통과 (**VVL 0/0**)
  - **`cook_3d` 오프라인 베이커 & Zero-Pop LOD:** `power_stone.gltf` 기준 시임 잠금 **`LOD0..3` = `152 → 76 → 38 → 15 tris`**, `HLOD` 드로우콜 **`1`**, Octahedral Impostor 커버리지 **`17.5%`** (`GoldenHammer` 파이터 `96 → 48 → 24 → 10 tris`)
  - **실측 멀티패스 GPU 타이밍 & 골든 SSIM (`engine_cli phase3-bench`, `640×360`, RTX 4080 SUPER):**
    - `stoneage_forest` (`birch_tree_00.gltf`, `6,068 tris`): **`0.054 ms`** (`scene_depth_and_pbr_pass 0.008 ms` / `lookdev_postfx_compute 0.009 ms` / `readback_transfer 0.036 ms`)
    - `stoneage_beach_prop` (`power_stone.gltf` + `.dds`): **`0.050 ms`**, 반복 골든 SSIM **`1.0000`**
    - `stoneage_pixelart_16bit`: **`0.057 ms`**, 표준 대비 16-bit 픽셀아트 변화 SSIM **`0.8981`** (mean abs diff `3.49`)
    - **VVL 에러 0건, 경고 0건**, 출력 PNG 시각 검증 통과 (`lookdev_postfx.comp` 이중 톤매핑 sRGB→선형→ACES→sRGB 보정 반영)
  - **정적 검증:** `ubuntunux-engine` 테스트 **53/53**, `GoldenHammer` 테스트 **13/13**, `fmt`/`clippy -D warnings` 경고 **0건**, 모든 `.rs` 파일 **`≤ 600 LOC`** (`29,831 LOC`)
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

### Phase 4: `blender_addon_v2` (5종 통합 제작) · `mesh.ingest_raw` · Live-Link *(완료)*

- **목표:** 시각화 가능한 5종 데이터(**`mesh`, `model`, `effect(fx)`, `game_scene`, `scenario`**)를 Blender 5.3 한곳에서 결정론적으로 제작·검수하고, **엔진 뷰포트 Live-Link**로 Godot/Unity급 시각 이터레이션을 확보합니다.
- **완료 검증 결과 (Exit Gate 통과):**
  - **`blender_addon_v2/` (Blender 5.3.1, 5도메인 통합 + `re3d.*` 오퍼레이터):** `export_mesh`(`GLTF_SEPARATE` + 건강성/`65-bone` 검증), `export_model`, `export_fx`, `export_scene`(`.scene` + 동시 `.hfield` `hole_mask`), `export_scenario`, `ingest_raw`, `live_link`, `operators` 구축 완료
  - **`GoldenHammer` 실전 정식 에셋 제작 & 더미 교체 (`tools/build_gh_assets_blender.py`):** 8종 `.gltf`+`.bin` 메쉬(`allied_vanguard 196t`, `earth_demon_lord 300t`, `golden_hammer 156t`, `vanguard_halberd 80t`, `boss_ash_warden 184t`, `boss_gate_breaker 196t`, `boss_mire_stalker 300t`, `zombified_levy 184t`), 3종 `.model`, 1종 `.fx`(`hammer_shockwave.fx`), 1종 `.scene`+`.hfield`(`hole_cells: 2`), 1종 `.scenario`(`crater_boss_intro.scenario`), `rig_validation_ok: true`
  - **`mesh.ingest_raw` (CLI & MCP 7번째 도구):** `earth_demon_lord.gltf`(`2.75m`) 및 `golden_hammer.gltf`(`1.55m`) 정규화 + `1.75m` 기준 실루엣 포함 **4방향 턴어라운드 시트 PNG(`1030×582`, VVL 0/0)** 시각 검증 통과
  - **Blender ↔ Engine Live-Link (`engine_runtime::live_link`):** TCP 4종 이벤트(`object_transform_update`, `light_update`, `fx_param_update`, `asset_exported`) 전수 수신 **`2.02~3.08 ms` 왕복(서버 처리 `4~68 µs`)**
  - **SuperCollider `.scd` 무인 하이브리드 `.bank` 빌드:** `boss_roar_quake.bank`(`-17.79 LUFS`, `-1.00 dBTP`, `DC -7.2e-10`, Low `78.0%`/Mid `22.0%`, 진단 **0건**) + 기존 `hammer_impact.bank` 총 2개 뱅크 `Data Atlas` 검증 통과
  - **실제 Blender 에셋 `gh_cli lookdev-shot` & `validate-campaign`:** `using_real_blender_meshes: true`, **3패스 GPU `0.050~0.060 ms`**, 골든 SSIM **`1.0000`**, 무기 소켓 스왑 SSIM **`0.9935`**, **VVL 0/0**, `55` 에셋 깨진 참조 **0건**, `UBPK 165 KB` 서명 스트리밍 통과
- **작업 목록:**
  1. `blender_addon_v2/`: `mesh`/리그, `model`(Dual-Slot/회전 복합 콜리전·레이어 마스크·`_camera_collision`/동적 본 소켓), `effect(fx)`(Geometry Nodes 프리뷰/익스포트), `game_scene`(CPU `.hfield` 동시 추출), `scenario`(타임라인·카메라·액터 트랙) 통합 및 고수준 `re3d.*` 오퍼레이터 제공 (`data.blend` 생성/Override 체인 제거 → 순수 텍스트 `game_data` ID 참조만 유지).
  2. **`mesh.ingest_raw` 파이프라인:** 외부/AI 생성 원시 FBX/GLB → 바닥 중앙 피벗·미터 치수 정규화·자동 디시메이트·PBR 알베도/러프니스 범위 클램프·콜리전/65-bone 웨이트 전이 → **1.75m 기준 캐릭터 실루엣과 함께 찍은 4방향 인게임 셰이더 비교 시트 PNG** 자동 출력.
  3. **Blender ↔ Engine Live-Link:** Blender에서 오브젝트·라이트·FX 파라미터 변경 시 `engine_runtime::bridge`로 열린 프리뷰 창에 즉시 동기화.
  4. `supercollider-mcp` + `.scd` 레시피 → `cook_audio` 하이브리드 `.bank` 무인 빌드 연결.
- **완료 검증 게이트 (Exit Gate):**
  - `blender-mcp`로 5종 샘플(`mesh`/`model`/`fx`/`scene`/`scenario`) 생성·익스포트 및 `mesh.ingest_raw` 4방향 시트 자가 검증 성공
  - Live-Link 실시간 반영 지연 확인 및 하이브리드 `.bank` 무인 빌드·`Data Atlas` 청음 검증 통과

---

### Phase 5: UI 코어 · 폰트 · 순수 Rust 3D 오디오 · 실입력 자동화/워치독 *(완료)*

- **목표:** 검증된 선언형 UI 방식을 계승하면서 순수 Rust 3D 오디오와 자동화 QA 워치독을 완성합니다.
- **완료 검증 결과 (Exit Gate 통과):**
  - **UI 코어 & 한글 폰트 (`sim_kits::ui_core` + `engine_render::font`):** `SlotMap` 2-Pass 레이아웃, 둥근 부모 `ClipMask`, 9-Slice, 게임패드/마우스 포커스, `query_ui_tree()` DTO, `swash 0.2.11` 기반 `NotoSansCJK-Regular.ttc` 자동 감지 + 4× 슈퍼샘플/S-커브 LUT (`engine_cli phase5-verify`: `36` 글리프 / 아틀라스 `28`종, 시각 확인 통과)
  - **순수 Rust 3D 공간 오디오 (`engine_runtime::audio`, `vorbis_rs`):** 실제 하이브리드 `.bank`(`hammer_impact`, `boss_roar_quake`) VFS 디코딩 및 독립 패닝/감쇠 검증 통과 (`left_pan_rms: [0.2366, 0.0]`, `right_pan_rms: [1.16e-8, 0.2650]`, `far_rms: [7.24e-10, 0.0166]`)
  - **2-Frame Ring 멀티스레딩 & 전용 Transfer Queue (`engine_runtime::platform` + `watchdog`):** `TwoFrameRenderRing::into_endpoints()` 로 데드락 없이 `Sim ↔ Render` 20프레임 파이프라이닝 + `HotReloadBridge` 이벤트 `1건` 수신, RTX 4080 SUPER 전용 Transfer Queue 패밀리 `1` 감지, `PlaytestWatchdog` `20프레임` 통과(**VVL 0/0**)
  - **4-Lane 고속 비행/텔레포트 스트리밍 스트레스 (`80틱`, `bytes_queued: 81,920 B`):** `floor_lock_rescues: 50`, **`floor_falls: 0`**, **`transfer_stall_ms: 0.0`**, **`ram_backpressure_violations: 0`**, `loaded_cells: 39`, `placeholder_hits: 80`, **`completed: 72`**, **`swaps_completed: 72`**, **`bytes_transferred: 65,808 B`**, **`lane4_preemptions: 20`**, **`cancelled_by_epoch: 24`**, `failed: 0`, **VVL 0/0**
  - **네트워크 롤백 & 보안 업로드 (`engine_runtime::net`):** UDP 루프백 `(Tick, PlayerId, InputFrame)` **tick 5 롤백 트리거 성공**, `verify_secure_upload` 정상 통과 및 변조 해시 거부 확인
  - **정적 검증:** `ubuntunux-engine` 테스트 **67/67**, `GoldenHammer` 테스트 **13/13**, `fmt`/`clippy -D warnings` 경고 **0건**, 모든 `.rs` 파일 **`≤ 600 LOC`** (`37,829 LOC`, 최대 `world.rs = 600 LOC`)
- **작업 목록:**
  1. `sim_kits::ui_core` + `engine_render::font`: `SlotMap` 2-Pass 레이아웃, **둥근 부모 렌더 영역 마스크 보존**, 3/9-Slice, 게임패드/마우스 포커스, `query.ui_tree` JSON 덤프, **`swash` 기반 한글 TTF 자동 감지 + 4× 슈퍼샘플 팽창/S-커브 LUT**, Python 프로시저럴 텍스처 스크립트 연동 유지.
  2. `engine_runtime::platform`: `winit` Swapchain 리사이즈/최소화 안전 복구, 커서 그랩 해제 훅, 멀티 게임패드 리바인딩, **`Sim ↔ Render` 2-Frame Ring 멀티스레딩 파이프라이닝 & Vulkan Dedicated Transfer Queue 무중단 스트리밍 스왑**.
  3. `engine_runtime::audio`: `kira`/`cpal` 3D 공간 오디오 런타임, 공간 인스턴스 업데이터, 버스 라우팅, 하이브리드 `.bank` 로더(`ADR-003`).
  4. `engine_runtime::bridge`, `net` & `engine_cli`: Phase 2에서 개통한 **페르소나 봇·`ImpactSync`/`LocomotionFeel`·`FlightRecorder` 워치독을 실입력/스왑체인/오디오/UI 풀 런타임에 승격 연결**(스왑체인 PNG 캡처, 노-치트 시나리오 러너), 및 선택형 **3rd-Party `quinn` QUIC / `renet` / `ggrs` 멀티플레이 & 보안 업로드 검증**.
- **완료 검증 게이트 (Exit Gate):**
  - 실입력 시나리오 러너 + 워치독이 실행 중인 게임에서 이동/상호작용/UI/핫리로드/스왑체인 캡처를 크래시·VVL 경고 없이 통과
  - **4-Lane 스트리밍 스트레스 테스트** (고속 비행/텔레포트 셀 전환 시 Transfer 스톨 `0ms`, RAM 백프레셔/OOM 위반 `0건`, 바닥 낙하 `0건`, VVL 에러 `0건`) 통과

---

### Phase 6: `studio_web` 실시간 튜닝 스튜디오 & `game_next` *(완료)*

- **목표:** Phase 1의 `Data Atlas`를 WebSocket 양방향 실시간 튜닝 보드로 확장하고 차기작 버티컬 슬라이스를 올립니다.
- **완료 검증 결과 (Exit Gate 통과 — 전체 로드맵 Phase 0-A ~ Phase 6 완수):**
  - **실시간 RFC 6455 WebSocket 튜닝 스튜디오 (`engine_runtime::{studio,studio_ws}` + `studio_web/` + `engine_cli studio`):** 외부 의존성 `0`개 순수 Rust HTTP+RFC 6455 WebSocket 서버(`StudioServer`), JSON Schema 자동 생성 슬라이더, 캔버스 커브 에디터, A/B 프리셋 즉시 전환, 밸런스·성능·Data Atlas 리포트 통합 보드 (`GoldenHammer` 연동 `55` 에셋 / 깨진 참조 **`0건`** / `17,843 B` HTML / `ws_roundtrip_ok: true` / `hot_reload_events: 3` / `final_generation: 6`)
  - **차기작 범용 버티컬 슬라이스 (`crates/game_next`, "Hearth & Ruin Frontier"):** 순수 텍스트 `game_data/frontier_catalog.json`(고유 아이템 6종·제작 레시피 2종·동적 수요/공급 시장·`UtilityBrain` 5액션·`StoryletDirector` 4스토리렛·A/B 프리셋), `FrontierPlugin`(`SimPlugin`), GPU/IO-0% `domain`, 60~250fps `app`
  - **전체 닫힌 루프 E2E (`game_next verify-e2e`, RTX 4080 SUPER, VVL 0/0):**
    - 통합 JSON Schema **`27`종**, 카탈로그 진단 **`0건`**, 240틱 쌍둥이 **`BLAKE3` 결정론 일치** (`d024a4cc...`), `SimPlugin` **`240`회** 호출
    - **`1,000`회 × 2프리셋 병렬 `sim-balance` (`24.42 ms`):** Preset A(`Cozy Frontier` 생존 **`99.7%`**, 승리 **`98.3%`**, 평균 골드 `468.2`, **5액션 전부 활성 `entropy 2.01 bits`**, **4스토리렛 전부 활성**: `friction 50.8%`/`warmth 28.7%`/`crisis 10.6%`/`milestone 9.9%`) vs Preset B(`Harsh Expedition` 생존 **`59.8%`**, 승리 **`86.1%`**, 평균 골드 `162.3`, `crisis 52.1%`, `entropy 1.22 bits`)
    - **MCP 에셋 추가 & 샌드박스 검증:** `engine_cli mcp-asset texture.inspect_and_cook` + `asset.search` **`mcp_asset_added: true`**, `2` 에셋 깨진 참조 **`0건`**, `custom_texture_loaded: true`(황금빛 선스톤 오벨리스크 PNG 시각 검증 통과)
    - **`Data Atlas`(`19,479 B`) + `studio_web`(`18,239 B`) + 라이브 WebSocket 왕복 (`hot_reload_events: 3`):** HTML 플레이스홀더 누락 **0건**
    - **성능 · 워치독 · 골든 프레임 회귀 (3패스 Look-Dev PostFX 실행):** **`207.1 fps` (`0.048 ms` GPU)**, `PlaytestWatchdog` `60프레임` 통과, 반복 골든 **`SSIM = 1.0000`**, **VVL 0/0**
  - **정적 검증:** `ubuntunux-engine` 테스트 **67/67**, `GoldenHammer` 테스트 **13/13**, `fmt`/`clippy -D warnings` 경고 **0건**, 모든 `.rs` 파일 **`≤ 600 LOC`** (`37,829 LOC`, 최대 `world.rs = 600 LOC`)
- **언어 중립 서브모듈 추출 준비 완료 (`ubuntunux_asset_manager` 계약):**
  - `cook_shd/export.rs`: `<shader>.spv` + `<shader>.reflect.json` 디스크 출력(`cook-shd` CLI & MCP 8번째 도구 `shader.cook`, 13/13 스위트 출력 통과)
  - `crates/forge_cli`: `engine_render`/`engine_runtime`/`sim_world`/`sim_kits`/`rapier3d`/`winit`/`ash` 의존성 **0%** (`cargo tree` 증명 통과)
  - `blender_addon_v2/preview_turnaround.py` + `ingest_raw.py`: `.blend` 원본 저장(`--save-blend`) + 순수 Python 소프트웨어 4방향 `1.75m` 턴어라운드 시트 PNG (`800×480`) + `--preview-cmd` 외부 렌더러 훅
  - `spec/`: `ASSET_FORMAT_SPEC.md`(Additive-Only 스키마/서브모듈 운영 규칙 + `UBPK` v1/`DDS` DX10/`.hfield`/`.reflect.json` 바이트 명세), `schemas/` `26`종, `golden_fixtures/` `33 KB` — Rust(`forge_cli verify-golden`) 및 순수 Python stdlib(`spec/verify_cross_lang.py`) 교차 검증 통과
- **검증 아티팩트 로컬 `tmp/` 보관 · 자동 정리 완료 (`StoneAge` 동일 방식):**
  - `tools/cleanup_tmp_runs.py` + `tools/verify_engine.py` + `run_test.sh`: `tmp/<YYYYMMDD_HHMMSS>_<tag>/` 날짜별 보관 및 기간(`7일`)·개수(`20개`)·용량(`500 MB`) 자동 정리(`min_keep=1`, 심볼릭 링크/비정형 폴더 보호, `--dry-run`, `--self-test`), CLI 기본 출력 경로 `tmp/latest/...` 전환, 양쪽 `.gitignore` `tmp/` 등록
- **작업 목록:**
  1. `studio_web/`: JSON Schema 자동 생성 슬라이더·커브 에디터, A/B 프리셋 즉시 전환 보드, 밸런스·성능 리포트 통합.
  2. `crates/game_next`: 차기작 고유 아이템·경제·전투/생활 규칙·`UtilityBrain` 액션·스토리렛을 순수 텍스트 `game_data` + `domain` 모듈로 작성.
- **완료 검증 게이트 (Exit Gate):**
  - 차기작 첫 버티컬 슬라이스가 인터랙티브 60~120fps 실행, 1,000회 병렬 `sim-balance` 리포트, `Data Atlas` 확인, MCP 에셋 추가 및 골든 프레임 회귀 검증 전 루프 통과

---

### Post-Phase 6: Asset Layer Overlay (`ADR-012`) & 레이어 인식 Blender 익스포트 *(완료)*

- **목표:** `StoneAge`식 `engine_resources` 파일 복사를 제거하고, 엔진/게임이 독립적으로 에셋을 소유·익스포트하며 런타임·스캔·패키징에서 **게임 우선 → 엔진 폴백**으로 병합하는 표준 규약을 정립합니다.
- **구현 항목:**
  1. `core_schema::asset_layer`: `AssetLayerManifest` 스키마(`AssetLayerManifest.schema.json`, `spec/schemas/` **`27`종**), 무-IO 검증 규칙(`schema_version`, `layer_id`, `mounts`, `parents`, `allowed_overrides`).
  2. `engine_runtime::vfs::layer_stack` & `pak_chunk` & `watcher`: `AssetLayerStack` DFS 탐색(순환/중복/깊이/종류 순서 검사), `open_project_vfs`, `PakBuilder::build_from_vfs`, `AutoCookWatcher::start_mounted`.
  3. `engine_pipeline::asset_db::layered` & `engine_cli asset-layers`: 우선순위 병합 스캔, `layer:<id>` 태그, 크로스-레이어 별칭 해소, `allowed_overrides` 위반 검출(`atlas`/`studio` 통합).
  4. `blender_addon_v2/asset_layer.py` + `operators.py` (`v2.1.0`): 표준 라이브러리 전용 `LayerExportContext`로 `.blend` 소유 레이어 마운트 내부 익스포트 격리, `re3d.show_asset_layer`, 미저장/탈출/미소유 접두사 차단.
  5. `ubuntunux-engine/asset_layer.json` + `tools/build_engine_assets_blender.py`: Blender 5.3.1로 엔진 기본 에셋 `9`개(`unit_cube`/`unit_sphere`/`ground_plane` `.gltf+.bin`, `default_lit.matinst`, `unit_cube.model`, `default_impact.fx`) 생성.
- **완료 검증 결과:**
  - `./run_test.sh --profile full --static --build` **`27/27` 통과** (`GoldenHammer` 테스트 `14/14`, `ubuntunux-engine` 테스트 `75/75`, `blender_addon_unittest` `4/4`, `clippy -D warnings`/`fmt` 0건, 모든 `.rs` **`≤ 600 LOC`** / 최대 `600`)
  - `engine_cli asset-layers --strict`: 엔진 단독 **`9`개 에셋(깨진 참조 `0`, 예상치 못한 덮어쓰기 `0`)**, `GoldenHammer` 스택 **`63`개(`golden_hammer: 54`, `ubuntunux-engine: 9`, 깨진 참조 `0`, 덮어쓰기 `0`)**
  - Blender 5.3.1 연산자 스모크 테스트 통과(미저장/`../escape.gltf`/`shaders/x.gltf` 차단) 및 `GoldenHammer` 재빌드 diff **`DIFF_CLEAN: IDENTICAL`**
  - `spec/schemas/` Additive-Only 확인(`AssetLayerManifest.schema.json` 1개만 추가, 총 `27`종) · `forge_cli verify-golden` & `verify_cross_lang.py` 통과

---

### Post-Phase 6: Closed-Loop Procedural Audio (`ADR-013`) & Deterministic Packaging *(완료)*

- **목표:** `StoneAge`의 폐루프 SuperCollider NRT + Python 음향 감사/폴리싱 파이프라인을 엔진 공통 규약(`ADR-013`)으로 이식하고, 호스트 게임 배포(`.zip`) 시 레이어 평탄화와 사전 컴파일 SPIR-V 번들링을 지원합니다.
- **구현 항목:**
  1. `core_schema::cooking` & `engine_pipeline::cook_audio`: `AudioLayerSpec.params: Option<serde_json::Value>` 및 `HybridAudioBankSpec.category: Option<String>` Additive-Only 추가, `render_scd_nrt_with_params`(`SC_PARAMS_JSON` 임시 파일 전달/정리).
  2. `tools/audio/`: `dsp_core.py`(레벨 보존형 `polish_audio` 추가), `sc_pipeline.py`(`SC_OUT_WAV`/`SC_PARAMS_JSON`, `bank` 서브커맨드: SC NRT → Critic → Polish → Rust `cook-audio` → Stage 4b 감사 → 원자적 커밋), `audit_audio.py`(레이어 인식 감사기), `templates/_template_nrt.scd`, `tests/test_dsp_core.py`(5종 단위 테스트).
  3. `tools/verify_engine.py`: `audio_dsp_unittest`(quick+full), `sc_pipeline_self_test`(full) 통합 및 `--self-test` 갱신.
  4. `spec/ASSET_FORMAT_SPEC.md` §3.4 & `spec/schemas/HybridAudioBankSpec.schema.json`: Additive-Only 스키마 동기화.
- **완료 검증 결과:**
  - `ubuntunux-engine` 정적 검증(`fmt`/`clippy -D warnings`/`cargo test --workspace`) 경고/실패 **0건**, 전체 `.rs` **`≤ 600 LOC`**
  - `python3 -m unittest discover -s tools/audio/tests -t tools/audio` **`5/5` 통과 (`0.030s`)**, `sc_pipeline.py --self-test` 통과(음성 사례 `+31.3 dB @ 2799 Hz` `metallic_ringing` 검출 / 양성 사례 `-22.0 LUFS` 통과)
  - `spec/schemas/` Additive-Only 확인(`HybridAudioBankSpec.schema.json`만 `params`/`category` 추가) · `forge_cli verify-golden` & `spec/verify_cross_lang.py` 통과
  - 호스트(`GoldenHammer`) 실전 검증: `boss_roar_quake`(`creature`: `-16.21 LUFS`, `-0.90 dB peak`, `6.43 dB` spike), `hammer_impact`(`sfx`: 더미 `hammer_transient.wav`를 `hammer_transient.scd`로 교체 후 `-15.73 LUFS`, `-1.12 dB peak`, `10.81 dB` spike) 모두 `audit_audio.py` **PASS**, `GoldenHammer` `./run_test.sh --profile full --static --build` **`30/30` 통과**(`28.3s`)
  - 배포 패키징 검증(`GoldenHammer/deploy.py`): Linux + Windows(`x86_64-pc-windows-gnu`, `+crt-static`) 동시 빌드 성공, `dist/GoldenHammer.zip` **`13.71 MB` (`14,376,640 B`, `77`파일)**, 압축 해제 후 `./gh_app --mode headless --max-frames 30` **`shader_source: "precompiled_spirv"`, `validation_errors: 0`**, `wine gh_app.exe --help` **PASS**

---

### Post-Phase 6: `ubuntunux_asset_manager` 공용 서브모듈 분리 및 다중 엔진 연동 *(완료)*

- **목표:** 언어·런타임 무관 공용 도구/계약(`core_ids`, `core_math`, `core_schema`, `engine_pipeline`, `forge_cli`, `spec/`, `shaders/`, `blender_addon_v2/`, `studio_web/`, `tools/audio/`, `visualize_data.py`, `cleanup_tmp_runs.py`)을 독립 저장소 [`ubuntunux_asset_manager`](https://github.com/ubuntunux/ubuntunux_asset_manager) (`c119df9`)로 추출하고, `ubuntunux-engine`·`ubuntunux-engine-hs`·`dino-lancer-v`에 서브모듈로 마운트합니다.
- **완료 검증 결과:**
  - `ubuntunux_asset_manager`: `./run_test.sh --profile full --static --build` **`7/7` 통과**, `cargo tree -p forge_cli` 런타임/렌더러 의존성 **0건**, `sc_pipeline.py bank` `forge_cli` 자동 탐색 스모크 테스트 **PASS**
  - `ubuntunux-engine`: 중복 디렉터리 제거 및 `Cargo.toml`/`asset_layer.json`/CLI/러너 경로 전환 완료, `./run_test.sh --profile full --static --build` **`16/16` 통과 (`58.0 s`)**
  - `GoldenHammer`: `./run_test.sh --profile full --static --build` **`31/31` 통과 (`40.6 s`)**, `python3 deploy.py --platforms auto` **`18.33 s`** (Linux+Windows, `dist/GoldenHammer.zip` **`13.71 MB` / `14,375,664 B`**, `precompiled_spirv`, VVL `0/0`, `wine` **PASS**)
  - `ubuntunux-engine-hs` & `dino-lancer-v`: 서브모듈 + `asset_layer.json` 배치 완료, `load_layer_stack` / `LayerExportContext` / `audit_audio.py` / `blender_addon_unittest`(`4/4`) / `engine_cli asset-layers --strict` 모두 **PASS**

---

### 3.8 Phase 0~6 구현 현황 정밀 감사 (Foundation 완료 vs 런타임 실연결 구분)

> [!IMPORTANT]
> Phase 0~6 완료 검증은 커널·파이프라인·정적/오프스크린 스모크 기준의 **기반(Foundation)** 완성입니다. 실제 게임 제작 돌입 전, 선언형/CPU 수학 스캐폴드와 실제 GPU·디바이스·런타임 연결 상태를 아래 기준으로 명확히 구분합니다.

| 영역 | 실구현 완료 (Production-Ready 기반) | 선언만 / CPU 수학만 / 런타임 미연결 (Phase 7~10 완성 대상) |
| :--- | :--- | :--- |
| **코어 & 파이프라인** | `core_*`, `SimWorld` 결정론/리플레이, VFS/UBPK/레이어(`ADR-012`), `cook_tex`/`cook_audio`/SC NRT(`ADR-013`), `Data Atlas`/`studio_web`, `deploy.py` | — |
| **렌더링 & 셰이더** | VK1.3 `DynamicRendering`/`Sync2`, `L1VramPool`, `GpuProfiler`, `static_pbr` 포워드 + `lookdev_postfx.comp` 오프스크린 | `RenderGraph` GPU 실행기/앨리어싱, **이중 해상도(`InternalRenderExtent`↔`DisplayOutputExtent`)**, `Dedicated Transfer VkQueue`, Live `2D/2DArray/3D/Cube` AOV 인스펙터, 전역 `Bindless` + `MaterialData` SSBO + `Hi-Z Indirect Draw`, 4-MRT `G-Buffer` & Slang 서피스 아키타입(`Standard`/`Skinned`/`Triplanar`/`Landscape CDLOD`/`Foliage Wind`/`Face`/`Stylized FX`/`DynamicStamp`), `Deferred Decal`, `CSM`/`DPSM`/Contact Shadow, `GTAO`/`SSR`/`SSGI`/동적 큐브맵 IBL, Compute Bruneton `Sky`/`Atmosphere`, `Froxel Fog`, Compute `FFT Ocean` & 통합 `Water`/`Waterfall`, **`TAAU+RCAS` & `RenderUpscaler`**, `Velocity Motion Blur`, `Bokeh DoF`, `CoD Tent Bloom`, `God-Rays`, `Auto-Exposure`, `AgX`/`ACES` + `32³` LUT, `Stylized Outline` & `16-Bit Retro`, 네이티브 UI/폰트/디버그 와이어 GPU 패스 |
| **스켈레탈 애니메이션 & Blender** | `blender_addon_v2` 기본 5종 JSON + `GLTF_SEPARATE` 정적 익스포트, `skinning.rs` 수학 유틸 | `export_anim.py`(분리형 공유 클립+마커) 및 MikkTSpace 탄젠트/자식 콜리전/소켓/씬 TRS 계층 추출, glTF 스킨·애니 디코더, Layer 1 `sim_kits::anim`(샘플러·블렌드·루트모션·IK·`AnimNotify`), 런타임 `.scene`/`.model`/`.matinst` 로더 |
| **물리 · 이동 · 전투 프레임워크** | `rapier3d` `HeightField`/동적 구/레이캐스트, `BoneCapsuleHitbox` 리와인드 링버퍼, `NavGrid`(A*/`FlowField`/`boids`) | 실제 SAH `CollisionBvh`, 복합 콜라이더/관절 제한 래그돌, `KinematicCharacterMotor`(경사/계단/벽/액터 분리), 3D 캡슐 스윕 `hit_query`, `InputBufferQueue`/`ActionTimeline`/`StatModifierStack`/`CameraRig`(락온·셰이크)/`NavAgent`/`TacticalFsm`/`WeightedSpawnDirector`, `evaluate_wardrobe_gift` 잔재 제거 |
| **VFX · 디바이스 IO · 상위 런타임** | `SpatialAudioEngine3D` 믹싱 수학(`vorbis_rs`), `GamepadRebindMap`, `ui_core` 2-Pass 레이아웃, `swash` 한글 아틀라스 | `CosmeticWorld` GPU 파티클/리본 트레일, `cpal` 오디오 출력 스레드 + 라우터, `gilrs` 게임패드 + 마우스 델타, UI 마우스 히트테스트/줄바꿈/범용 `L10nCatalog`, `.scenario` 실행기, 버전 관대형 세이브/옵션 IO, 인게임 `EngineCommand` 콘솔, `2-Frame Ring` 런타임 모드 |

---

## 4. 게임 제작 돌입을 위한 프로덕션 엔진 · 범용 프레임워크 세부 구현 계획 (Phase 7 ~ Phase 10)

### 4.1 단계별 목표 및 최종 목표 (Final Goal)

- **단계별 목표:**
  1. **Phase 7 (`7-A`~`7-F`):** `StoneAge`/`RustEngine3D` 100% 그래픽스 패리티 + 차세대 확장(`Dual-Res RenderGraph`, `Hybrid G-Buffer Deferred + Hi-Z Indirect + Bindless`, Slang 서피스 아키타입 전체, `Deferred Decal`/`CSM`/`DPSM`/`GTAO`/`SSR`/`SSGI`/동적 IBL, Compute `Bruneton Sky`/`Froxel Fog`/`FFT Ocean`·통합 `Water`/`Waterfall`, `TAAU+RCAS`/`RenderUpscaler`/`Bokeh DoF`/`Motion Blur`/`Bloom`/`God-Rays`/`AgX`·`ACES`+`32³` LUT/`16-Bit Retro`, 네이티브 UI/폰트/디버그 오버레이 및 런타임 `.scene`/`.model` 로더) 개통.
  2. **Phase 8 (`8-A`~`8-C`):** `blender_addon_v2` 실전 익스포터(분리형 공유 애니메이션 클립 + 계층 추출), Layer 1 고정 틱 결정론 `sim_kits::anim`, SAH BVH·Kinematic 모터·3D 본-캡슐 스윕 `hit_query`·관절 래그돌 완성.
  3. **Phase 9 (`9-A`~`9-C`):** 장르 불변 액션/전술/내비/스폰 프레임워크, `CosmeticWorld` GPU 파티클/트레일, 순수 Rust `cpal`/`gilrs` 디바이스, 시나리오·세이브/옵션·디버그 콘솔·`2-Frame Ring` 연결.
- **최종 목표 (Phase 10 — Game Production Entry Gate):**
  - 엔진 코어, 장르 불변 `sim_kits` 프레임워크, Blender/SuperCollider 제작→쿠킹→런타임 파이프라인을 **100% 완성**하고, `GoldenHammer` 내 **최소 검증 샌드박스(플레이어 1캐릭터 + 더미/보스 1타겟)**로 종단 검증을 통과하여 **코드 하드코딩 없이 즉시 `GoldenHammer` 본편 리소스 및 게임 로직 제작에 돌입할 수 있는 상태**를 확정합니다.

### 4.2 `StoneAge` / `RustEngine3D` 이식 경계 기준표 (`ADR-014`)

| 구분 | 대상 | 원칙 |
| :--- | :--- | :--- |
| **이식·현대화 (엔진 코어)** | `RenderGraph` 실행기, `Dual-Res RenderGraph`, `G-Buffer Deferred` + `Hi-Z Indirect`/`Bindless`/`MaterialData` SSBO, Slang 서피스 아키타입 전체(`Triplanar`/`Landscape CDLOD`/`Foliage Wind`/`Face`/`Stylized FX`/`DynamicStamp`), `Decal`/`CSM`/`DPSM`/Contact Shadow/`GTAO`/`SSR`/`SSGI`/동적 큐브맵 IBL, Bruneton `Atmosphere`/`Sky`, `Froxel Fog`, Compute `FFT Ocean`·통합 `Water`/`Waterfall`, `TAAU+RCAS`/`RenderUpscaler`/`Motion Blur`/`Bokeh DoF`/`CoD Tent Bloom`/`God-Rays`/`Auto-Exposure`/`AgX`·`ACES`+`32³` LUT/`Outline`/`16-Bit Retro`, Live AOV 인스펙터, glTF 스킨/애니/탄젠트 로더, GPU 파티클/트레일, `UI`/`swash`/디버그 와이어 패스, `cpal`/`gilrs`/마우스 델타, 세이브/옵션 IO, 콘솔 브릿지 | 전역 로케이터/`RcRefCell`/`*mut`/`'a` 전염/`Instant::now`/SDL·C DLL **전면 배제**, `rhi_vk` 외 `unsafe_code = "forbid"`, 파일 `≤ 600 LOC`, `ubuntunux_asset_manager` **Additive-Only** |
| **일반화 이식 (`sim_kits`)** | `anim`(샘플러·블렌드·루트모션·IK·`AnimNotify`), SAH `CollisionBvh`, `KinematicCharacterMotor`, `hit_query`, 관절 래그돌, `InputBufferQueue`, `ActionTimeline`, `StatModifierStack`, `CameraRig`, `NavAgent`, `TacticalFsm`+`AiProfile`, `WeightedSpawnDirector`, `scenario_coop`, `ui_core`/`l10n` | 특정 게임 열거형/공식/이름 **0%**, GPU/IO/OS 시계 **0%**, 순수 데이터 주입 & `BLAKE3` 결정론 유지 |
| **이식 제외 (게임 특화 로직)** | `fishing/*`, `coop_actions/*`(애정/생활), `cave_mural`, `koa_charm`, `living_home`, 크래프트 `recipes`, `wardrobe`(기존 `evaluate_wardrobe_gift` 정리), `actions_social/routine`, `bubbles`, 수영/젖음/추위, `RaptorLeap`/`BullCharge`, `game_scenarios/*`, 바이옴 앰비언스 존 | `ubuntunux-engine` 유입 금지. `GoldenHammer` 고유 규칙(강인도·패리·콤보·보스 패턴·캠페인 전선 딜레마)은 호스트 `gh_domain`에만 구현 |

---

### 4.3 세부 구현 단계 (13개 독립 검증 가능 서브-Phase)

*(전체 도메인별 원본↔신규 매핑은 [`ARCHITECTURE.md` §8.6](ARCHITECTURE.md) 참조)*

#### Phase 7-A: `RenderGraph` 실제 GPU 실행기 · 이중 해상도(`Render` ↔ `Display`) · `L1VramPool` 앨리어싱 · Dedicated Transfer Queue · Live AOV Inspector *(완료)*
- **목표:** 문자열 선언형 `RenderGraph`를 실제 Vulkan 1.3 커맨드 실행기로 전환하고, 업스케일러 대응 이중 해상도 규약·오프스크린/스왑체인 단일 경로·전 타겟 실시간 AOV 인스펙터를 개통합니다.
- **대상 파일 (`≤ 600 LOC`):** `engine_render/src/{render_graph.rs, render_graph_types.rs, rg_executor.rs}`, `engine_render/src/rhi_vk/{context.rs, transfer.rs, allocator.rs, aov_images.rs, aov_pass.rs, rg_helpers.rs, rg_backend.rs, draw.rs, renderer.rs}`, `engine_render/src/passes/aov_inspector.rs`, `ubuntunux_asset_manager/shaders/glsl/postfx/aov_inspector.comp`
- **구현 항목:**
  1. `RenderFeature::record_gpu` 훅 및 `RgGpuCommandSink` 실행기(`rg_executor.rs`), `RgUsage`→`vkCmdPipelineBarrier2`(`cmd_image_barrier2_ex`/`cmd_buffer_barrier2`) 변환.
  2. `L1VramPool::allocate_aliased_images`(`VK_IMAGE_CREATE_ALIAS_BIT`) 기반 비중첩 수명 Transient RT 메모리 앨리어싱 실할당.
  3. **이중 해상도(`DualResolutionConfig`: `InternalRenderExtent` `0.5x~1.0x` + Negative Mip Bias `log2(scale)` ↔ `DisplayOutputExtent` `1.0x` 네이티브)** 리소스 스케일 규약 및 `render_offscreen`/`render_to_window` 단일 `RenderGraph` 실행 통합.
  4. `VkContext` Dedicated Transfer `VkQueue` 및 `VkTimelineSemaphore`(`vkQueueSubmit2`) 실생성·동기화 연결(`benchmark_async_transfer`).
  5. `Live RenderGraph AOV Inspector`(`aov_inspector.comp`, `48B` push constant): `2D`/`2DArray`/`3D`(Froxel)/`Cube`(IBL) 전 RenderTarget 실시간 열람.
- **완료 검증 결과 (Exit Gate 통과):**
  - **정적 검증:** `ubuntunux_asset_manager`, `ubuntunux-engine`, `GoldenHammer` 3개 저장소 `fmt`/`clippy -D warnings`/`test` 경고·실패 **0건**, 전체 `.rs` 파일 **`≤ 600 LOC`** (`allocator.rs 599`, `rg_backend.rs 494`, `aov_pass.rs 472`)
  - **통합 러너 (`./run_test.sh --profile full --build`):** **`26/26` PASS (`30.96 s`)** (`engine_phase7a_verify` `1,014.8 ms`, `gh_lookdev_shot` `0.049 ms` / `SSIM 1.0000`, `game_next_verify_e2e`, `verify_cross_lang` PASS)
  - **실측 텔레메트리 (RTX 4080 SUPER, VVL `0/0`):**
    - Dedicated Transfer Queue (`family 1`): `262,144 B` 업로드 **`0.147 ms`**, **`graphics_stall_ms: 0.0`**, `timeline_value: 1`
    - Dual-Res `0.67x` (`429×241 → 640×360`, `mip_lod_bias: -0.5778`): 4패스 **`0.048 ms` GPU**, **`transient_saved_bytes: 442,368 B`** (`1,769,472 → 1,327,104 B`, **25.0% 실절감**)
    - 분리 리사이즈 `800×450 @ 0.67x` (`536×302`) vs 네이티브 `1.0x`: **`SSIM = 0.9909`**
    - Live AOV 4종(`internal_color` 2D, `aov_demo_2d_array` 2×2 타일, `aov_demo_3d_froxel` 3×3 타일, `aov_demo_cube_ibl` Equirectangular) PNG 시각 확인 완료 (`arr_vs_3d SSIM = 0.8529`, `3d_vs_cube SSIM = 0.7907`, **VVL `0/0`**)

#### Phase 7-B: 통합 지오메트리 아레나 · `Hi-Z` GPU-Driven Indirect Draw · 전역 `Bindless` · 4-MRT `G-Buffer` & 데이터 드리븐 Slang 서피스 아키타입 스위트 *(완료)*
- **목표:** `StoneAge/src/render_pass/*`의 모든 불투명 서피스 도메인을 Rust 보일러플레이트 0줄·128B PushConstant 한계 돌파(`MaterialData` SSBO) 구조로 이식·고도화합니다.
- **대상 파일 (`≤ 600 LOC`):** `engine_render/src/rhi_vk/{arena.rs, bindless.rs, indirect.rs, gbuffer_targets.rs, gbuffer.rs}`, `engine_render/src/passes/dynamic_surface.rs`, `engine_cli/src/phase7b_cmd.rs`, `ubuntunux_asset_manager/shaders/slang/{common/bindless.slang, passes/{gbuffer_standard, gbuffer_skinned, gbuffer_triplanar, gbuffer_landscape_cdlod, gbuffer_foliage_wind, gbuffer_character_face}.slang}`, `ubuntunux_asset_manager/shaders/glsl/culling/{generate_min_z, hiz_cull}.comp`
- **구현 항목:**
  1. 통합 `GeometryArena` VB·IB + `InstanceDataGpu`(176B) SSBO + **`MaterialDataGpu`(128B) SSBO** + Current/Previous Bone Palette SSBO.
  2. Reversed-Z `Hi-Z` 피라미드(`generate_min_z.comp`) 및 `hiz_cull.comp` 프러스텀/오클루전 컬링 → `vkCmdDrawIndexedIndirectCount`(미지원 시 `vkCmdDrawIndexedIndirect` 폴백).
  3. 전역 `Set 0` Bindless `Sampler2D[1024]` 테이블(`PARTIALLY_BOUND | UPDATE_AFTER_BIND`, `NonUniformResourceIndex`).
  4. `DynamicRendering` (`LOAD_OP_CLEAR`, `VkRenderPass` 0개) 4-MRT G-Buffer(`rt0_albedo_emissive`, `rt1_material_vnorm`, `rt2_normal_shading`, `rt3_velocity[RG16F]`) + Reversed-Z `D32_SFLOAT` 깊이.
  5. **Slang 서피스 아키타입 7종 완성:** `gbuffer_standard`(+Unlit Emissive), `gbuffer_skinned`(65-bone + `prev_bones`), `gbuffer_triplanar`, `gbuffer_landscape_cdlod`(5레이어 Stochastic + `CDLOD` 모핑 & `Hole Mask`), `gbuffer_foliage_wind`(캔틸레버 바람 + 이전 프레임 바람 `SceneVelocity`), `gbuffer_character_face`(분리형 표정 UV), `DynamicSurfaceStampFeature`(더티/클린 게이트).
- **완료 검증 결과 (Exit Gate 통과):**
  - **셰이더 스위트 (`compile_phase7b_shader_suite`):** **`14/14` 컴파일 · `spirq` 리플렉션 통과** (`12` Slang + `2` GLSL, 최대 PushConstant **`112 B ≤ 128 B`**, 링크 진단 **0건**)
  - **실측 텔레메트리 (`engine_cli phase7b-verify`, RTX 4080 SUPER, VVL `0/0`):**
    - `1,024` 인스턴스(3메쉬 / 8머티리얼 SSBO / Bindless 텍스처) → **`indirect_draw_calls: 1`** (`vkCmdDrawIndexedIndirectCount`), 프러스텀 컬링 **`visible_instances: 823 / 1,024`** (`201`개 GPU 컬링)
    - 3패스 GPU 총 **`0.041~0.047 ms`** (`hiz_cull_compute 0.013 ms`, `gbuffer_4mrt_indirect 0.024~0.030 ms`, `generate_min_z_compute 0.003 ms`)
    - 비영 `SceneVelocity`: **`31,067` 픽셀** (`max_velocity_magnitude: 0.0238`)
    - 5종 AOV PNG(`gbuf_albedo`, `gbuf_material`, `gbuf_normal`, `gbuf_velocity`, `hiz_mip0`) 시각 확인 완료, `DynamicSurfaceStampFeature` 클린/더티 게이트 통과, **VVL `0/0`**
  - **정적 검증:** 3개 저장소 `fmt`/`clippy -D warnings`/`test` 경고·실패 **0건**, 전체 `.rs` **`≤ 600 LOC`** (`indirect.rs 586`, `context.rs 574`, `gbuffer.rs 522`)

#### Phase 7-C: 디퍼드 데칼 · `Camera-Relative` `CSM`/`DPSM`/접촉 그림자 · Compute `GTAO`/`SSR`/`SSGI` · 동적 큐브맵 IBL · Tiled/Clustered 디퍼드 라이팅 ✅ 완료
- **목표:** `RustEngine3D`에서 검증된 그림자·AO·GI·반사·동적 IBL 수식을 순수 Compute/DynamicRendering 패스로 승격하고, 고정 라이트 배열 한계와 데칼 부재를 보완합니다.
- **원본 참조:** `render_shadow.rs`, `render_shadow_dpsm.frag`, `render_shadow_ao.frag`, `render_ssr.frag`, `render_ssgi.frag`, `RenderContext_LightProbe`, `{convolve,prefilter,blend}_cube_map.comp`, `composite_gbuffer.frag`
- **대상 파일 (`≤ 600 LOC`):** `engine_render/src/passes/{shadow_csm.rs, decal.rs, ss_gi.rs, light_probe.rs, deferred_light.rs}`, `engine_render/src/rhi_vk/{cube_image.rs, ibl_probe.rs, ss_gi_pass.rs, deferred_setup.rs, deferred_lighting.rs}`, `engine_cli/src/phase7c_cmd.rs`, `ubuntunux_asset_manager/shaders/glsl/lighting/{deferred_decal, gtao_bent_normal, ssr_trace, ssgi_trace, blend_cube_map, convolve_cube_map, prefilter_cube_map, deferred_lighting}.comp`
- **완료 검증 결과 (`2026-12-28`, RTX 4080 SUPER):**
  - **8종 GLSL Compute 셰이더 스위트:** `8/8` 컴파일 및 `spirq` 리플렉션 통과 (`max_push_constant_bytes: 32 B <= 128 B`, 진단 `0건`)
  - **실전 검증 (`engine_cli phase7c-verify`, `640×360`):**
    - 5종 `ShadingModelId`(`DefaultLit`/`SubsurfaceFace`/`Foliage`/`StylizedToon`/`Unlit`) + **4개 인플레이스 `Deferred Decal`** + **128개 동적 포인트 라이트** + 동적 큐브맵 IBL(`blend 0.55` → `convolve` → `prefilter`)
    - 9패스 GPU 총 **`0.2218 ms`** (`hiz_cull 0.0096`, `gbuffer_4mrt_indirect 0.0145`, `generate_min_z 0.0031`, `deferred_decals 0.0061`, `dynamic_ibl 0.0143`, `gtao_bent_normal 0.0174`, `ssr_trace 0.0225`, `ssgi_trace 0.0123`, `deferred_lighting 0.1219 ms`)
    - `repeat_golden_ssim = 1.0000`, `decal_delta_ssim = 0.9632 (< 0.998)`, `lights_delta_ssim = 0.9462 (< 0.98)`
    - 4종 AOV PNG(`lit_final`, `gtao_bent_normal`, `ssr`, `ssgi`) 시각 확인 완료, **VVL `0/0`**
  - **CPU/RenderGraph 검증:** 텍셀 스냅 4-Cascade `CSM`, `DpsmShadowAtlasLayout`, `LightProbeScheduler`, 5종 Phase 7-C `RenderFeature` 그래프 컴파일 통과

#### Phase 7-D: 하이엔드 환경 · 볼류메트릭 포그 · Compute `FFT Ocean` & 통합 `Water`/`Waterfall` · 절차적 FX ✅ 완료
- **목표:** 하늘·대기·구름·볼류메트릭 안개·바다·호수·강·폭포·동굴 수면 및 절차적 화염/오라를 `StoneAge`/`RustEngine3D` 동등 이상 품질로 완성합니다.
- **원본 참조:** `precomputed_atmosphere/*`(6종 LUT + 스카이 돔), `volumetric_fog_{inject,integrate}.comp`, `fft_ocean/*`, `render_water.glsl`, `ocean_water_shading.glsl`, `render_stylized_fx.glsl`
- **대상 파일 (`≤ 600 LOC`):** `engine_render/src/passes/{atmosphere.rs, froxel_fog.rs, ocean_water.rs, stylized_fx.rs}`, `engine_render/src/rhi_vk/{volume_image.rs, translucent_pipe.rs, env_scene_setup.rs, env_scene_record.rs, env_scene_pass.rs}`, `engine_cli/src/phase7d_cmd.rs`, `ubuntunux_asset_manager/shaders/glsl/{atmosphere/atmo_{transmittance, irradiance, scattering, sky_composite}, volumetrics/froxel_{inject, integrate}, ocean/fft_ocean_spectrum}.comp`, `ubuntunux_asset_manager/shaders/slang/passes/{water_surface, forward_stylized_fx}.slang`
- **완료 검증 결과 (`2026-12-28`, RTX 4080 SUPER):**
  - **11종 셰이더 스위트:** `7` GLSL Compute + `2` Slang VS/FS 페어(`water_surface`, `forward_stylized_fx`) `11/11` 컴파일 및 `spirq` 리플렉션 통과 (`max_push_constant_bytes: 64 B <= 128 B`, 진단 `0건`)
  - **실전 검증 (`engine_cli phase7d-verify`, `640×360` 분화구 호수 + 절벽 폭포 + 오라 쉴드):**
    - 6패스 GPU 총 **`0.0431 ms`** (`opaque_crater_gbuffer 0.0113`, `bruneton_atmo_luts 0.0061`, `froxel_fog_3d 0.0072`, `fft_ocean_spectrum 0.0020`, `atmo_sky_composite 0.0082`, `forward_water_and_fx 0.0082 ms`)
    - `repeat_golden_ssim = 1.0000`, `day_vs_twilight_ssim = 0.9254 (< 0.95)`, `day_vs_night_ssim = 0.7965 (< 0.90)`, `fog_delta_ssim (night) = 0.7880 (< 0.99)`
    - 6종 PNG(`env_day`, `env_twilight`, `env_night`, `atmo_transmittance_lut`, `froxel_fog_slice`, `fft_ocean_disp_foam`) 시각 확인 완료, **VVL `0/0`**, **`29/29` PASS**

#### Phase 7-E: Temporal 업스케일러(`TAAU + RCAS` · `RenderUpscaler`) & 시네마틱/아티스틱 Post-FX 모듈 스위트 ✅ 완료
- **목표:** `render_final.frag`(874줄 단일 패스)와 `render_taa`/`render_motion_blur`를 독립 토글 가능한 Compute `RenderFeature` 체인으로 분해하고, 하이엔드 업스케일링 및 영화적 후처리 전종을 완성합니다.
- **원본 참조:** `render_taa.frag`, `render_motion_blur.frag`, `render_final.frag`, `render_bloom_*.frag`, `compute_focus_distance.comp`, `depth_of_field.frag`, `light_shaft.frag`
- **대상 파일 (`≤ 600 LOC`):** `engine_render/src/upscaler.rs`, `engine_render/src/passes/{taau_rcas.rs, motion_blur.rs, bokeh_dof.rs, bloom_godrays.rs, tonemap_grade.rs}`, `engine_render/src/rhi_vk/{postfx_lut.rs, postfx_setup.rs, postfx_record.rs, postfx_tail.rs, postfx_pass.rs}`, `engine_cli/src/{phase7e_cmd.rs, phase7e_scene.rs}`, `ubuntunux_asset_manager/shaders/glsl/postfx/{taau_resolve, rcas_hdr, motion_blur, bokeh_dof, bloom_dual_filter, god_rays, auto_exposure, tonemap_grade, stylized_outline, retro_16bit}.comp`
- **완료 검증 결과 (`2026-12-28`, RTX 4080 SUPER):**
  - **10종 GLSL Compute 셰이더 스위트:** `10/10` 컴파일 및 `spirq` 리플렉션 통과 (`max_push_constant_bytes: 48 B <= 128 B`, 진단 `0건`)
  - **실전 검증 (`engine_cli phase7e-verify`, `0.67x 429×241 → 1.0x 640×360` 4프레임 Halton 지터):**
    - 11패스 GPU 총 **`0.0594 ms`** (네이티브 `1.0x`: `0.0553 ms`)
    - `repeat_golden_ssim = 1.0000`, `taau_vs_native_ssim = 0.9835 (≥ 0.88)`, **`rcas_sharpness_ratio = 1.3854 (+38.5% 선명도)`**
    - 개별 토글 델타 SSIM: `motion_blur 0.9905`, `bokeh_dof 0.8570`, `bloom_godrays 0.9253`, `agx_vs_aces 0.8302`, `lut_warm 0.9878`, `outline 0.9301`, `retro_16bit 0.8158`
    - 9종 PNG(`native_100x`, `taau_067x_rcas`, `ab_*`) 시각 확인 완료, **VVL `0/0`**, **`30/30` PASS**

#### Phase 7-F: 네이티브 해상도 GPU 오버레이(`UI`/`swash` 폰트/`Sprite2D`/`3D DebugWire`·선택 외곽선) & 런타임 `.scene`/`.model`/`.matinst` 로더 ✅ 완료
- **목표:** 업스케일 블러 없는 `1.0x` 네이티브 오버레이를 완성하고, 코드에 에셋 경로를 하드코딩하지 않고 데이터 파일만으로 씬·모델·재질·한글 HUD·콜리전 와이어를 즉시 구동합니다.
- **대상 파일 (`≤ 600 LOC`):** `engine_render/src/passes/{ui_overlay.rs, debug_wire.rs}`, `engine_render/src/rhi_vk/{overlay_setup.rs, overlay_record.rs, overlay_pass.rs}`, `engine_runtime/src/scene_loader.rs`, `engine_cli/src/{phase7f_cmd.rs, phase7f_scene.rs}`, `ubuntunux_asset_manager/shaders/slang/passes/debug_wire.slang`
- **완료 검증 결과 (`2026-12-28`, RTX 4080 SUPER — Phase 7 전체 완료):**
  - **4종 Slang 오버레이 셰이더 스위트:** `sprite_2d.slang` + `debug_wire.slang` VS/FS `4/4` 컴파일 및 `spirq` 리플렉션 통과 (`max_push_constant_bytes: 96 B <= 128 B`, 진단 `0건`)
  - **실전 검증 (`engine_cli phase7f-verify`, `0.67x 429×241 → 1.0x 640×360`):**
    - `VirtualAssetIo` 경유 `crater_lake_rim.scene`(`.hfield`, `allied_vanguard`/`earth_demon_lord` `.gltf`+`.dds`, `.model`, `.matinst`) 하드코딩 0줄 로드 + `HotReloadBridge` 라이브 리로드(`reload_generation: 1`) 및 `standalone_in_memory_fallback` 검증 통과
    - 4패스 GPU 총 **`0.0316 ms`** (standalone **`0.0352 ms`**), `glyphs_emitted: 25`, `debug_wire_vertices: 146`, `ui_indices: 180`
    - `overlay_delta_ssim = 0.8787 (< 0.96)`, `repeat_golden_ssim = 1.0000`, `hud_region_sharpness = 29.48 vs 0.00`
    - `scene_067x_no_overlay.png` / `scene_067x_native_1x_overlay.png` 시각 확인 완료(분화구 호수 지형·양측 액터·선명한 `1.0x` 한글 HUD·3D 선택/콜리전 와이어), **`31/31` PASS (`50.57 s`)**, **VVL `0/0`**

#### Phase 8-A: `blender_addon_v2` 실전 익스포터 완성 & glTF 스킨/애니 디코더 ✅ 완료
- **목표:** 실제 게임 제작에 쓸 수 있는 Blender → 엔진 5종+애니메이션 에셋 익스포트/디코드 루프를 완성합니다.
- **대상 파일 (`≤ 600 LOC`):** `ubuntunux_asset_manager/crates/core_math/src/coords.rs`, `ubuntunux_asset_manager/crates/core_schema/src/anim.rs`, `ubuntunux_asset_manager/blender_addon_v2/{export_mesh.py, export_anim.py, export_model.py, export_scene.py, export_fx.py, export_scenario.py}`, `engine_render/src/assets_skinned.rs`, `engine_cli/src/phase8a_cmd.rs`
- **완료 검증 결과 (`2026-12-28`, Blender 5.3.1):**
  - Layer 0 Additive-Only: `convert_gltf_bone_matrix_rh_to_lh`(`F * M * F`, `det > 0`) + `SkeletonData`/`BoneDefDto`/`AnimClipData`/`AnimChannelDto`/`AnimEventMarker` 스키마 등록(기존 `25`종 무변경)
  - `blender_addon_v2`: MikkTSpace 탄젠트, Blender 5.3 slotted Action 분리형 공유 클립(`.gltf`+`.anim.json`) & 내장 클립 겸용, `UCX_/UBX_/USP_/UCP_`+`_camera_collision`·본 소켓·씬/FX/시나리오 계층 추출 (`blender_addon_unittest` **`7/7` PASS**)
  - `engine_cli phase8a-verify` 실측: `rig_bones: 5`, `vertices: 24`, `indices: 36`, `has_tangents: true`, `max_weight_sum_err: 0.0`, `min_ibm_determinant: 1.0`, **`max_rest_skin_err: 5.68e-8`**, `embedded_clips: 1`, `split_clips: ["idle", "walk", "attack_heavy"]`, `attack_marker_count: 2` (`attack_has_ranged_hit: true`), `animated_bone_delta: 0.1788`, `hfield: true`, `colliders: 2` (`camera` 포함), `sockets: 1`
  - **`32/32` PASS (`57.04 s`)**, `forge_verify_golden` & `verify_cross_lang` PASS, VVL **`0/0`**

#### Phase 8-B: Layer 1 고정 틱 결정론 스켈레탈 애니메이션 프레임워크 (`sim_kits::anim`) ✅ 완료
- **목표:** 애니메이션·소켓·루트모션·이벤트를 시뮬레이션 권위로 올려 헤드리스/리플레이/렌더가 동일하게 동작하게 합니다.
- **대상 파일 (`≤ 600 LOC`):** `sim_kits/src/anim/{mod.rs, skeleton.rs, clip.rs, blend.rs, layer_mask.rs, root_motion.rs, ik.rs, notify.rs}`, `engine_render/src/skinning.rs`(재익스포트 전환), `engine_cli/src/phase8b_cmd.rs`
- **완료 검증 결과 (`2026-12-28`, RTX 4080 SUPER):**
  - Layer 1 순수 CPU(`unsafe_code = "forbid"`, GPU/IO 0%) 이관 완료: 60 Hz 샘플러, 크로스페이드, 1D/2D 블렌드 스페이스, 상/하체 마스크·애디티브, 루트모션 래핑 추출·XZ 제거, 비율 보존 리타게팅, 해석적 2-Bone 발/에임 IK + 후방 반구 감쇠, 제네릭 태그 `AnimNotify`, 동적 본 소켓(`hand_r_weapon`)
  - `engine_cli phase8b-verify`: `10,000틱` 쌍둥이 `BLAKE3` 일치 (`b15489a6...`), `root_motion_distance: 366.62 m`, `triggers/enters/exits: 208/208/208`, **`ik_foot_error_m: 7.60e-8 m`**, **`foot_skate: 4.80 cm/s`**, 리타게팅 길이 보존/후방 에임 감쇠 `0.0` 통과
  - `phase8b_anim_filmstrip.png`(`1034×584`, `4×3` 12프레임 관절 포즈 + `hand_r_weapon` 황금해머 스윙) 시각 확인 완료, **`33/33` PASS (`53.69 s`)**, VVL **`0/0`**

#### Phase 8-C: 공간 SAH BVH · 결정론 Kinematic 캐릭터 모터 · 3D 본-캡슐 스윕 히트 쿼리 · 관절 제한 래그돌 ✅ 완료
- **목표:** 3D 액션·RPG·FPS가 공통으로 쓰는 물리 충돌·이동·근접/원거리 타격 판정 코어를 완성합니다.
- **대상 파일 (`≤ 600 LOC`):** `sim_kits/src/{spatial_bvh.rs, motor_kinematic.rs, hit_query.rs}`, `sim_kits/src/physics/{mod.rs, shapes.rs, ragdoll.rs}`, `engine_cli/src/phase8c_cmd.rs`
- **완료 검증 결과 (`2026-12-28`, RTX 4080 SUPER — Phase 8 전체 완료):**
  - `CollisionBvh`: 8-bin 3축 SAH AABB 트리 + near-first 레이캐스트 (`512`볼륨 → `255`노드, **`12`노드 방문 / `42×` 프루닝**, 브루트포스 완전 일치) + Box/Sphere/Capsule/Convex 복합 셰이프(`CompoundCollider`)
  - `KinematicCharacterMotor`: 경사 제한(`65°` 차단), 계단 스텝업(`0.30 m` **4/4 등반**), 벽 슬라이딩(`132`회, 터널링 `0`), 액터 캡슐 분리, 코요테/선입력 점프, 감쇠 외부 임펄스 (`360틱` 쌍둥이 `BLAKE3` 일치, 바닥 낙하 `0`)
  - `sim_kits::hit_query`: `hand_r_weapon` 소켓 궤적 서브스텝 캡슐 스윕 + `HitFilterSet` 중복 적중 차단 (`hits: 1`, 1틱 섭동 분기 검증 완료)
  - 관절 제한(`GenericJointBuilder` `LOCKED_SPHERICAL_AXES` + `AngX/Y/Z` 대칭 한계) `rapier3d 0.36` 5-본 래그돌 (`min_y: 0.299`, `max_span: 0.846 m`)
  - `phase8c_collision_overlay.png`(`DebugWire` 오버레이) 시각 확인 완료, **`34/34` PASS (`58.68 s`)**, VVL **`0/0`**

#### Phase 9-A: 범용 액션 타임라인 · 선입력 버퍼 · 카메라 리그 · `NavAgent` · 전술 AI · 가중치 스폰 ✅ 완료
- **목표:** 특정 게임 규칙 없이 데이터 주입만으로 구동되는 범용 액션/전술/군집 프레임워크를 완성하고 라이프심 잔재를 제거합니다.
- **대상 파일 (`≤ 600 LOC`):** `sim_kits/src/{action_timeline.rs, input_buffer.rs, stat_modifier.rs, camera_rig.rs, nav_agent.rs, tactical_ai.rs, spawn_director.rs}`, `sim_kits/src/agent_ai/{utility.rs, mod.rs}`(`evaluate_wardrobe_gift`/`WardrobeDecision` 제거), `engine_cli/src/phase9a_cmd.rs`
- **완료 검증 결과 (`2026-12-29`):**
  - `sim_kits/src/` 내 `wardrobe` 잔재 **0건** 확인 (`game_next`는 로컬 헬퍼로 치환해 RNG/밸런스 결과 무변경)
  - `engine_cli phase9a-verify`: `50 agents × 20,000 ticks` (`1,000,000` agent-ticks × 쌍둥이 2회 **`214.1 ms`**), **`twin_hashes_match: true`** (`81b6af8c...`), `fsm_transitions: 327,497`, `action_cancel_succeeded: true`, `stat_modifier_expired: true`, `camera_collision_clamped: true`, `camera_shake_applied: true`, `nav_stuck_recoveries_tested: true`, `spawned_wave_total: 30`
  - `phase9a_atlas_tables.json` (`AiProfile` 곡선/`SpawnDirectorConfig`/`ActionTimelineDef`/`CameraRigConfig` + JSON Schema) 출력 확인, **`35/35` PASS (`57.85 s`)**, VVL **`0/0`**

#### Phase 9-B: `CosmeticWorld` GPU 파티클/리본 트레일 & 순수 Rust 입력(`gilrs`)·오디오(`cpal`)·UI 상호작용 ✅ 완료
- **목표:** 시뮬레이션 결정론을 전혀 오염시키지 않으면서 시각 VFX, 실제 게임패드/마우스 입력, 실제 3D 오디오 출력, 실사용 UI를 연결합니다.
- **대상 파일 (`≤ 600 LOC`):** `sim_world/src/cosmetic.rs`, `engine_render/src/{passes/particles_fx.rs, rhi_vk/particles_setup.rs, rhi_vk/particles_pass.rs}`, `ubuntunux_asset_manager/shaders/glsl/fx/particle_sim.comp`, `ubuntunux_asset_manager/shaders/slang/passes/fx_translucent.slang`, `ubuntunux_asset_manager/crates/engine_pipeline/src/cook_shd/suite_fx.rs`, `engine_runtime/src/{input_devices.rs, audio_device.rs}`, `sim_kits/src/{ui_core.rs, l10n.rs}`, `engine_cli/src/phase9b_cmd.rs`
- **완료 검증 결과 (`2026-12-29`, RTX 4080 SUPER):**
  - **셰이더 스위트 (`compile_phase9b_shader_suite`):** `3/3` 컴파일 · `spirq` 리플렉션 통과 (`particle_sim.comp` + `fx_translucent.slang` VS/FS, 최대 PushConstant **`64 B ≤ 128 B`**, 진단 **0건**)
  - **격리·결정론 & GPU VFX (`engine_cli phase9b-verify`):** FX/오디오 ON vs OFF `SimWorld` `BLAKE3` 100% 일치(`fce5baa6...`), GPU Compute 파티클 **`256`개** + 무기 리본 트레일 **`114`정점** 총 **`0.0513 ms`**, `fx_delta_ssim: 0.9762`, `repeat_golden_ssim: 1.0000`, `phase9b_vfx_off.png`/`phase9b_vfx_trails.png` 시각 확인 완료
  - **오디오·입력·UI:** `cpal_hardware` 실장치 초기화(헤드리스 폴백 완비), `.bank` **`2`종** 로드, 보이스 스틸링 **`10`건**, BGM 크로스페이드 PASS, `ImpactSync` **`0.0 ms`**, `gilrs` 게임패드(`headless_fallback: false`)+Raw 마우스 델타→`InputBuffer`, `ui_core` 호버/클릭 & EN/KR `L10nCatalog`·줄바꿈 PASS
  - **`audit_audio.py` PASS (`banks=2, failed=0, warnings=0`), `--profile full --static --build` `42/42` PASS (`60.91 s`, 런타임 `36/36`), VVL `0/0`**

#### Phase 9-C: 시나리오 컷신 실행기 · 버전 관대형 세이브/옵션 IO · 인게임 `EngineCommand` 콘솔 · `2-Frame Ring` 모드 ✅ 완료
- **목표:** 컷신 연출, 영속 저장, 실시간 디버깅, 멀티스레드 파이프라이닝 등 상용 게임 제작 필수 런타임 셸을 마감합니다.
- **대상 파일 (`≤ 600 LOC`):** `sim_kits/src/scenario_coop.rs` (`532`), `engine_runtime/src/{persistence.rs (306), console_overlay.rs (320), runner_pipelined.rs (133), runner.rs (596)}`, `engine_cli/src/phase9c_cmd.rs` (`317`)
- **완료 검증 결과 (`2026-12-29`, RTX 4080 SUPER — Phase 9 전체 완료):**
  - `.scenario` v2 컷신(`ScenarioPlayer`): Catmull-Rom 스플라인 + 하드 컷(`is_cut: true`), 액터 트랙, 단발 큐 **`2`건**, 컷신 중 입력 차단 확인 및 `ControlMode::Gameplay` 깔끔한 인계 PASS
  - 버전 관대형 Save/Options IO(`PersistenceStore`): 구 v1 누락 필드/`"nightmare_dlc"`→`SaveDifficulty::Unknown`, 미래 v3 미인식 필드(`future_guild_rank`, `future_hdr_nits`) 왕복 보존, 원자적 저장+`BLAKE3` 체크섬 및 변조 차단 PASS
  - 인게임 디버그 콘솔(`DebugConsoleOverlay`): `spawn`/`tuning`/`entities`/`world`/raw `query` 왕복 및 UI 오버레이(`2`쿼드/`7`라벨) 출력 PASS
  - **`PipelinedTwoFrameRing` (`bounded(2)`, 무-`Mutex`):** Vulkan 1.3 **`120`프레임 / `120`틱 / 제출 `120` / 데드락 `0건` / 평균 `0.0106 ms` GPU**, **`--profile full --static --build` `43/43` PASS (`57.88 s`, 런타임 `37/37`), VVL `0/0`**

#### Phase 10: 게임 제작 돌입 최종 검증 게이트 (Minimal Reference Sandbox & Cross-Project Freeze) ✅ 완료
- **목표:** 전체 엔진·범용 프레임워크·제작 파이프라인을 **최소 레퍼런스 샌드박스(플레이어 1캐릭터 + 더미/보스 1타겟)**로 종단 관통 검증하고 본편 제작 돌입을 선언합니다.
- **대상 파일 (`≤ 600 LOC`):** `GoldenHammer/crates/gh_domain/src/{sandbox.rs (598), sandbox_rig.rs (115)}`, `GoldenHammer/crates/gh_cli/src/{phase10_cmd.rs (254), phase10_render.rs (444)}`, `ubuntunux-engine/crates/sim_world/src/cosmetic.rs` (`.fx` 별칭), `ubuntunux-engine/crates/sim_kits/src/scenario_coop.rs` (`.scenario` 별칭), `ubuntunux-engine/tools/verify_engine.py` (`phase9b`/`phase9c` 편입)
- **완료 검증 결과 (`2026-12-29`, RTX 4080 SUPER — Phase 7~10 전체 완료 · 게임 제작 돌입 게이트 통과):**
  - **최소 1v1 레퍼런스 샌드박스 (`gh_cli phase10-sandbox`):** `open_project_vfs(".")`로 Blender 익스포트 실에셋(`crater_lake_rim.scene`/`.hfield`, `allied_vanguard`/`earth_demon_lord` `.model`/`.gltf`/`.dds`, `hammer_shockwave.fx`, `crater_boss_intro.scenario`, `.bank` 2종) 하드코딩 0줄 로드
    - `cutscene_handed_over: true`, `determinism_isolated: true` (`2a29b07e...`), `hits_landed: 7`, `boss_hp_after: 0.0`, **`impact_sync_max_ms: 0.0`**, `foot_skate: 4.5 cm/s`
    - `cpal_hardware` (`2` `.bank`, RMS>0), `gilrs` (`headless_fallback: false`), `console_verified: true`, `persistence_verified: true`, `watchdog_passed: true`
    - Vulkan 1.3 GPU: `ParticlesFxPass` **`48` 파티클 / `102` 리본 정점 / `0.042 ms` / `delta_ssim: 0.9657`** + `NativeOverlayPass` **`47` 한글 글리프 / `0.033 ms`**, `phase10_sandbox_vfx.png` & `phase10_sandbox_hud.png` 시각 확인 완료, **VVL `0/0`**
  - **3개 저장소 통합 풀 러너 100% PASS:**
    - `ubuntunux_asset_manager`: **`11/11` PASS (`8.64 s`)**
    - `ubuntunux-engine`: **`28/28` PASS (`55.45 s`)**
    - `GoldenHammer`: **`44/44` PASS (`47.56 s`)**
  - **결정론적 크로스 플랫폼 패키징 (`python3 deploy.py --platforms auto`, `24.5 s`):** `dist/GoldenHammer.zip` **`15.06 MB` (`15,791,314 B`, `77`파일, `layer_overrides: 0`)**, Linux + Windows(`x86_64-pc-windows-gnu`, `cpal`/`gilrs` 포함) 빌드 성공, 압축 해제 실행 `precompiled_spirv` **VVL `0/0`**, `wine gh_app.exe --help` **PASS** → **`GoldenHammer` 본편(6개 지역·보스 4종·전선 캠페인 통합) 제작 돌입 준비 완료.**

#### 실시간 통합 풀 그래픽스 파이프라인 활성화 (`VkRenderer` + `gh_app` + `deploy.py`) ✅ 완료
- **목표:** 개별 검증 패스에 나뉘어 있던 Phase 7-B ~ 9-B 전 현대 그래픽스 기능을 단일 실시간 `VkRenderer` 경로(windowed 스왑체인 + headless 오프스크린 공통)에 통합해 기본 활성화합니다 (`retro_16bit`만 HD 선명도 유지를 위해 OFF, UI 토글은 추후 UI 완성 시 추가 예정).
- **대상 파일 (`≤ 600 LOC`):** `ubuntunux_asset_manager/shaders/glsl/{lighting/deferred_lighting_hdr.comp, atmosphere/atmo_deferred_composite.comp}`, `engine_pipeline/src/cook_shd/{suite_fx.rs, mod.rs}`, `engine_render/src/rhi_vk/{full_gfx_types.rs (205), full_gfx_setup.rs (372), full_gfx_defaults.rs (278), full_gfx_record.rs (433), full_gfx_present.rs (424), full_gfx_runtime.rs (577), renderer.rs (517), draw.rs (598), postfx_record.rs (447), deferred_setup.rs (540), particles_setup.rs (270), bindless.rs (475)}`, `GoldenHammer/crates/gh_cli/src/export_cmd.rs (148)`, `GoldenHammer/crates/gh_app/src/{full_shaders.rs (157), shaders.rs (208), app.rs (531), main.rs (227)}`, `GoldenHammer/deploy.py`
- **완료 검증 결과 (`2026-12-29`, RTX 4080 SUPER):**
  - Additive-Only Linear-HDR `deferred_lighting_hdr.comp` + `atmo_deferred_composite.comp` 추가, `present_srgb` 스테이징 복사로 `*_SRGB` 스왑체인 이중 감마 방지, `retro_16bit` OFF + `ACES Filmic` + 절제된 `Froxel Fog`/Bloom/`32³` Warm LUT/아웃라인 + `1.0x` 네이티브 한글 `swash` HUD 배너 적용
  - `gh_app --mode headless --max-frames 24`: **`0.313 ms` GPU**, `full_graphics_enabled: true`, **`VVL 0/0`**, `final_frame.png` 시각 확인 완료
  - 3개 저장소 정적 검증(`fmt`/`clippy -D warnings`/`test`) 및 전체 러너 통과: `ubuntunux_asset_manager` **`7/7` (`4.69 s`)**, `ubuntunux-engine` **`23/23` (`34.16 s`)**, `GoldenHammer` **`44/44` (`79.41 s`)**
  - `python3 deploy.py --platforms auto` (`23.85 s`): `dist/GoldenHammer.zip` **`15.74 MB` (`16,504,656 B`, `147`파일, `full_gfx/` 35종 사전 컴파일 SPIR-V 포함)**, 압축 해제 헤드리스 `precompiled_spirv` + `full_graphics_enabled: true` + **VVL `0/0`**, `wine gh_app.exe --help` **PASS**

#### `gh_app` Phase 10 풀스택 통합 & 엔진 런타임 확장 훅 (`engine_runtime` + `engine_render` + `gh_app`) ✅ 완료
- **목표:** `phase10-sandbox` 검증 기능 전체를 실제 실행 앱 `gh_app`에 통합하고, 필요한 범용 엔진 훅(`on_pre_render`, `TextInput`, 추가 `RuntimeKey`, 스키닝 SSBO/파티클 버스트/커스텀 리본/`extra_hud_labels`)을 제공합니다.
- **대상 파일 (`≤ 600 LOC`):** `ubuntunux-engine/crates/engine_runtime/src/{runner_types.rs (158), runner.rs (585)}`, `ubuntunux-engine/crates/engine_render/src/rhi_vk/{resources.rs (482), full_gfx_types.rs (212), full_gfx_defaults.rs (304), full_gfx_runtime.rs (598)}`, `GoldenHammer/crates/gh_domain/src/{sandbox.rs (598), sandbox_ext.rs (226), lib.rs}`, `GoldenHammer/crates/gh_app/src/{scene_assets.rs (335), hud_and_io.rs (286), app.rs (560), main.rs (237)}`, `GoldenHammer/deploy.py`
- **완료 검증 결과 (`2026-12-29`, RTX 4080 SUPER):**
  - `gh_app` 실에셋 로드(`crater_lake_rim.scene`/`.hfield`, `allied_vanguard`/`earth_demon_lord`/`golden_hammer.gltf` 소켓, `hammer_shockwave.fx`, `crater_boss_intro.scenario`, `hammer_impact.bank`/`boss_roar_quake.bank`), `cpal`/`gilrs`/마우스, `M`/`Tab` 캠페인 전선 지도 UI(호버·클릭), `` ` ``/`F1` 콘솔, `F5`/`F9` `PersistenceStore`(원자적+`BLAKE3`) 통합 완료
  - 3개 저장소 `fmt`/`clippy -D warnings`/`cargo test` **전부 0경고·0실패**, `gh_app` 전투(`0.314 ms` GPU, `cutscene_handed_over: true`) · 컷신(`0.318 ms` GPU) `final_frame.png` 시각 확인(보스 HP 배경판 포함), **VVL `0/0`**
  - 전체 러너 통과: `ubuntunux_asset_manager` **`7/7` (`4.58 s`)**, `ubuntunux-engine` **`23/23` (`34.38 s`)**, `GoldenHammer` **`44/44` (`74.91 s`)**
  - `python3 deploy.py --platforms auto` (`24.22 s`): `dist/GoldenHammer.zip` **`16.57 MB` (`17,377,076 B`, `147`파일, `precompiled_spirv`, `full_graphics_enabled: true`, `phase10_stack_active: true`, `wine` PASS, VVL `0/0`)**

#### `StoneAge Ultra` 렌더러 1:1 패리티 & 무로직 절차적 쇼케이스 (방식 A) ✅ 완료
- **목표:** 게임 로직 없이 `StoneAge` `RenderQualityLevel::Ultra` 최상위 옵션과 동일한 전 렌더링 서브시스템을 동시 구동·검증하고, 자급자족 절차적 쇼케이스(`engine_render::ultra_showcase`, `gh_app --ultra-showcase`, `gh_cli ultra-showcase-gate`)를 제공합니다.
- **대상 파일 (`≤ 600 LOC`):**
  - `ubuntunux_asset_manager`: `crates/engine_pipeline/src/cook_shd/{mod.rs, suite_ultra.rs}` (`31`종 Ultra 추가 셰이더), `shaders/slang/passes/{shadow_depth, shadow_depth_skinned, water_surface_ultra}.slang`, `shaders/glsl/{atmosphere/{atmo_multiscatter, cloud_noise_bake, atmo_deferred_composite}, culling/hiz_cull_ultra, lighting/{brdf_lut, cluster_cull, scene_color_mips, sky_cubemap_gen, ssgi_trace_ultra, ssr_trace_ultra, deferred_lighting_hdr}, ocean/fft_ocean_{h0, time, ifft, assemble}, postfx/{tonemap_grade, ultra_aov_view}, volumetrics/froxel_inject_ultra}.comp`
  - `ubuntunux-engine`: `crates/engine_render/src/rhi_vk/{cluster_lights, hiz_culler_setup, hiz_culler_ultra, ibl_probe_ultra, ocean_pass, ocean_record, ocean_water_pipe, shadow_pass, shadow_pass_pipe, skinned_arena, full_gfx_{config, frame_prep, gbuffer, history, record_env, ultra_setup, ultra_stages, upload}, allocator_tests}.rs`, `crates/engine_render/src/ultra_showcase/{mod, textures, meshes, presets, materials, scene}.rs`, `crates/engine_render/src/{capture.rs, lib.rs}`, `crates/engine_runtime/src/runner_types.rs`
  - `GoldenHammer`: `crates/gh_app/src/{ultra_showcase.rs, full_shaders.rs, main.rs}`, `crates/gh_cli/src/{ultra_showcase_cmd.rs, export_cmd.rs, main.rs}`
- **주요 수정/정합:** Phase 7-D `water_surface.slang` 3-바인딩 호환 유지(`water_surface_ultra.slang` 분리), `atmo_sky_composite_spv` 11-바인딩 연동, `HiZCullerUltra` 정적 `cull_set_pass1/2`, 프레임 0 바다 텍스처 클리어 & `deferred_lighting_ultra` 이전 IFFT 실행, 스카이 픽셀 `alpha = 0.0` 합성, 바다 파고(`amp 0.0045`, `h ∈ [-0.52, 0.52]`), 이중 감마 제거(`agx_punchy` 선형 반환, `target_key 0.18`, `fog_density 0.0022`), `water_set` `DEPTH_READ_ONLY_OPTIMAL`(VVL 에러 `294→0`), G-Buffer/섀도/바다 정점 속성 정합(VVL 경고 `14→0`), 600 LOC 초과 파일 전수 분할 완료.
- **완료 검증 결과 (`2026-12-30`, RTX 4080 SUPER, `1280×720`):**
  - `gh_cli ultra-showcase-gate`: **`all_passed: true`**, **VVL `0/0`**, **`all_archetypes_active: true`** (`[110, 1, 1, 63, 1, 5]`, `water_draws: 2`, `translucent_draws: 4`, `total: 187`, `visible: 181`), **`preset6_hiz_culled: 48`**, **8/8 SSIM 피처 토글 PASS** (`csm_pcss 0.9387`, `dpsm 0.9389`, `ocean_ifft 0.9373`, `ocean_anim 0.9514`, `clouds 0.9492`, `tod_sunset 0.9179`, `froxel 0.9577`, `gtao_ssr_ssgi 0.9618`), 프리셋 휘도 `0.487~0.551`
  - `gh_app --ultra-showcase --mode headless --max-frames 30`: **VVL `0/0`**, `avg_gpu_ms: 7.06 ms`, `gh_app` 기존 회귀(`--skip-cutscene`, 20프레임): **VVL `0/0`**, `avg_gpu_ms: 5.30 ms`, `gh_cli export-shaders` `full_gfx/` **`63` `.spv`** 출력 성공, 6프리셋+황혼+AOV PNG 시각 확인 완료
