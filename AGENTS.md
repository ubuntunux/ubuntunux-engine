# ubuntunux-engine 에이전트 작업 규칙 (`AGENTS.md`)

이 저장소에서 수행하는 모든 작업은 아래 **작업 완료 4단계 게이트**와 **핵심 아키텍처 불변식**을 반드시 준수합니다.

상세 설계 및 로드맵은 다음 문서를 기준으로 합니다.
- 아키텍처 설계서: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) (ADR-001 ~ ADR-014 포함)
- 상세 구현 계획서: [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md)

---

## 0. 기능 이식 전 업스트림 재분석 게이트 (Pre-Port Upstream Re-Audit)

`RustEngine3D` 및 `StoneAge`는 계속 빠르게 변경되므로, **기능·모듈을 옮겨올 때마다 과거 스냅샷이나 기억에 의존하지 않고 반드시 아래 절차를 먼저 수행**합니다.

1. **최신 업스트림 상태 확인 (읽기 전용):**
   - `git -C /mnt/Workspace/StoneAge log -n 10 --oneline` 및 `git -C /mnt/Workspace/StoneAge/RustEngine3D log -n 10 --oneline`으로 최신 커밋/변경 내역을 확인합니다.
   - 원격 GitHub 동기화 여부가 중요할 때 `git ls-remote https://github.com/ubuntunux/StoneAge HEAD` 및 `git ls-remote https://github.com/ubuntunux/RustEngine3D HEAD`로 로컬과 원격 `HEAD`를 대조합니다. (`/mnt/Workspace/StoneAge`에는 절대 쓰지 않습니다.)
2. **대상 서브시스템 재분석:**
   - 이식할 모듈의 현재 `.rs` 파일, `Cargo.toml`, 셰이더, `.agents/skills/` 문서를 다시 읽어 신규 의존성·불변식·성능/버그 수정 사항을 추출합니다.
3. **문서 우선 동기화:**
   - 새로 확인된 서브시스템·규약·의존성과 갱신된 기준선 커밋 SHA를 [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) 및 [`docs/IMPLEMENTATION_PLAN.md`](docs/IMPLEMENTATION_PLAN.md)에 먼저 반영한 뒤(또는 같은 작업에서 함께 갱신) 구현을 진행합니다.

- **현재 감사 기준선 (`2026-12-28`):** `RustEngine3D @ 33629d9` (`67,081 LOC`) · `StoneAge @ d2b7a9ab` (`175,566 LOC`)

---

## 1. 작업 완료 4단계 게이트 (Mandatory Task Completion Gate)

모든 구현/수정 작업은 사용자에게 완료 보고를 하기 전, 반드시 아래 4단계를 순서대로 통과해야 합니다.

1. **의도 대조 & 정적 검증 (Intent & Static Verification)**
   - 사용자의 모든 요청 사항과 아래 6대 불변식(`≤ 600 LOC`, `unsafe_code = "forbid"`, Layer 0/1 결정론 등)을 코드 변경과 대조합니다.
   - 아래 명령을 모두 통과시킵니다 (경고 0건, 실패 0건; 호스트 루트에서 `audit_spec_stubs.py`·`audit_invariants.py` 병행):
     ```bash
     cargo fmt --all -- --check
     cargo clippy --workspace --all-targets -- -D warnings
     cargo test --workspace
     ```
     (`clippy.toml`이 `Instant::now`/`SystemTime::now`/`HashMap`/`HashSet`을 기계적으로 차단합니다.)
2. **실행 / 플레이 테스트 (Phase-Appropriate Playtest)**
   - 단위 테스트 통과만으로 끝내지 않고, 현재 Phase에 맞는 실제 실행/플레이 테스트를 수행하여 의도대로 동작하는지 결과물을 직접 확인합니다.
   - **Phase 0-A (Headless Kernel / CLI):** `engine_cli` 종단 실행 (`dump-schemas --out-dir`, `headless-sim --commands-file ... --verify-determinism --dump-frame-packet`, `inspect-fixtures`)으로 스키마 파일, 보간 행렬/AABB, `BLAKE3` 해시 검증.
   - **Phase 0-B ~ Phase 4 (Offscreen Renderer / MCP Resource Factory / Data Atlas):** 실제 `StoneAge` 픽스처로 `engine_cli offscreen-shot` 또는 `mcp-asset`을 실행하고, 생성된 PNG(및 2D `EntityId` BBox JSON)를 시각적으로 확인하며 Vulkan Validation Layer 에러 0건 및 GPU/오디오/텍스처 JSON 텔레메트리를 확인. Phase 1+에서 비-Blender 데이터/파이프라인 변경 시 `engine_cli atlas` / `tools/visualize_data.py` 웹 `Data Atlas` 출력도 함께 검증하고, 모션·전투·감각·AI 변경 시 `capture-filmstrip`, `replay-debug`, `ImpactSync`/`LocomotionFeel`/`FunProxyReport` 텔레메트리도 함께 검증.
   - **Phase 5+ (Interactive Runtime):** 인터랙티브 실행(윈도우/입력/오디오/UI/라이브 `engine_runtime::bridge` 핫리로드) 또는 자동화 시나리오 플레이 테스트로 실사용 흐름을 검증.
   - 검증 및 플레이 테스트 출력은 Git 무시 대상인 프로젝트 로컬 `tmp/<YYYYMMDD_HHMMSS>_<tag>/`에 날짜별로 보관하며, `./run_test.sh` 실행 시 `tools/cleanup_tmp_runs.py`가 기간(기본 `7일`)·개수(기본 `20개`)·용량(기본 `500 MB`) 초과분을 오래된 순으로 자동 정리합니다(최소 `1개`·비정형 폴더/심볼릭 링크 보호). 직접 CLI 호출 기본값도 로컬 `tmp/latest/...`를 사용합니다.
3. **변경 내역 점검 · 문서 국소 동기화 · 간결한 커밋 초안 작성 (`git commit` / `git push` 직접 실행 금지)**
   - 코딩 시 대형 마크다운 대신 호스트의 `python3 scripts/dump_api_header.py --scope engine` (또는 `--crate ...`) 자동 시그니처 헤더를 우선 참조합니다.
   - 엔진 설계(`What`) 또는 마일스톤 Phase 상태가 바뀐 경우에만 **모든 검증 통과 후 맨 마지막에 1회**, 관련 섹션만 국소 패치합니다(일상 게임 작업 중에는 `@frozen` 상태 유지, 변동 `LOC`/테스트 수 하드코딩 갱신 면제).
   - `git status` 및 `git diff --stat`으로 의도하지 않은 변경이나 임시/스크래치 파일이 섞이지 않았는지 확인합니다.
   - **에이전트는 절대 직접 `git commit`, `git push`를 실행하지 않습니다.** (커밋과 push는 사용자가 변경 내역을 확인한 뒤 직접 수행합니다.)
   - 커밋 메시지 초안은 장황하지 않게 **Conventional Commit 제목 + 핵심 불릿 3~5줄**로 간결하게 작성해 코드 블록으로 남기며, 게임 프로젝트와 함께 수정한 경우에도 **통합된 단일 커밋 메시지 초안 1개**로 작성합니다.
4. **마일스톤 브리핑 (Architecture & Review Briefing)**
   - 클릭 가능한 파일 링크, 핵심 계약/불변식 요약, 정적 검증 및 플레이 테스트 결과, 그리고 **제안 커밋 메시지 초안**을 간결하게 보고합니다.

---

## 1.5 Rust 네이티브 Type-First 3-진입 파이프라인 (대안 A) & 문서 동결 규칙

완료된 Phase 0~10 엔진 코어와 대형 마크다운 문서는 평소 게임 작업 시 **`@frozen`**으로 유지하며, 엔진 코드를 직접 수정할 때도 호스트 `GoldenHammer/AGENTS.md §1.5`와 동일한 **3-진입 파이프라인(`진입 A / B / C`) + `What`/`How` 라우팅 + `_arg` `todo!("spec: ...")` 스텁 관용구 + 검증 후 마크다운 1회 국소 패치** 규칙을 따릅니다.

---

## 2. 6대 핵심 아키텍처 불변식 (요약)

1. **Zero Lifetime Infection & No Global Pointers:** `static mut` 전역 로케이터 및 `'a` 전염 금지. `Handle<T>`, `EntityId`, `WidgetId`, 128-bit BLAKE3 `AssetGuid` 사용. Layer 2 Vulkan/FFI 경계 외 `unsafe_code = "forbid"`.
2. **World-as-Value & Strict Sim/IO Split:** Layer 0(`core_*`), Layer 1(`sim_world`, `sim_kits`)는 GPU/윈도우/오디오/파일시스템/OS 시계 의존성 0%. `clippy.toml`의 금지 메서드(`Instant::now`, `SystemTime::now`) 준수.
3. **CPU-First Spatial Authority:** GPU `CaptureHeightMap` 의존 없이 오프라인 `.hfield` + `CollisionBVH` 사이드카로 헤드리스 공간 질의 보장.
4. **Unified Command/Query Bus & Code-First Schema:** `core_schema`의 `EngineCommand`/`EngineQuery`/`Diagnostic`/`RenderFramePacket`을 단일 진실 원천으로 유지 (`schemars::JsonSchema`).
5. **Declarative RenderGraph & Universal SPIR-V (Slang-First Surface + Legacy Compute/PostFX GLSL):** Vulkan 1.3(`DynamicRendering`, `Synchronization2`, `Hybrid G-Buffer Deferred (4-MRT + Reversed-Z + Camera-Relative + Hi-Z GPU-Driven Indirect Draw + Bindless) + Forward Translucent`) 런타임은 SPIR-V + `spirq` 리플렉션만 소비하며(`push_constant ≤ 128B`, `mat3` 16B 정렬 검증), 신규/월드 서피스 셰이더는 `slangc`, 패스 독립형 Compute/LUT/PostFX `.glsl` 셰이더는 `glslangValidator`로 병행 컴파일합니다.
6. **Small-File (`≤ 600 LOC`) & Cohesive 9-Crate (+ `game_next`) 4-Layer DAG:** 단일 `.rs` 파일 600줄 이하를 유지하되, 과분할을 피해 엔진 9개 도메인 크레이트(`core_ids`, `core_math`, `core_schema`, `sim_world`, `sim_kits`, `engine_render`, `engine_runtime`, `engine_pipeline`, `engine_cli`) + 차기작 `game_next`의 단방향 의존성만 허용합니다.

---

## 3. 확정 ADR 포인터

- **ADR-001:** 독립 저장소 + `/mnt/Workspace/StoneAge/resources` **읽기 전용** 픽스처 마운트 (절대 `StoneAge`에 쓰기 금지)
- **ADR-002:** SPIR-V 단일 백엔드 + Slang-first(서피스/신규, `slangc`) / 패스 독립형 Compute·LUT·PostFX GLSL(`glslangValidator`) 병행 인제스트 + `spirq` 리플렉션 (G-Buffer 4-MRT 서피스 & 라이팅/화면 공간 GI 컴퓨트 표준)
- **ADR-003:** 순수 Rust 오디오 스택 (`kira`/`cpal` 3D 믹서) + 하이브리드 `.bank`(실음원 Foley + SuperCollider `.scd` NRT 합성)
- **ADR-004:** `hecs` + `slotmap` + `BTreeMap` `ComponentRegistry` 결정론적 `SimWorld`
- **ADR-005:** AI 주도 구현·검증 + 마일스톤 아키텍처 브리핑 & 리뷰
- **ADR-006:** 리소스 제작 3원화(Blender: `mesh`/`model`/`effect(fx)`/`game_scene`/`scenario`, 스키마 텍스트 + 웹 브라우저 `Data Atlas`: 비공간 `game_data`/메타데이터/2D 스프라이트·타일, 선언형 `SlotMap` + Python 스크립트: UI) 및 엔진 9-크레이트(+ `game_next`) 통합 토폴로지
- **ADR-007:** 네이티브 Vulkan 1.3 우선 + 보안 스트리밍(`VirtualAssetIo` 트레이트 하위 경계 정의 + `engine_runtime::vfs` 구현체: `rustls` TLS 1.3 + `ed25519` 서명 매니페스트 + `BLAKE3` 청크 + Data-Only, 직접 `std::fs` 금지) + `quinn`/`renet`/`ggrs` 멀티플레이 경계(`(Tick, PlayerId, InputFrame)`; 크로스-ISA RTS 락스텝은 `enhanced-determinism` 별도 활성)
- **ADR-008:** `Hybrid SimWorld`(`hecs` + `Typed Resources` + `SlotMap` + Sim/Cosmetic 분리), 3단 결정론 멀티스레딩(2-Frame Ring + `rayon` Read-Only Gather→정렬→순차 Apply + Async Transfer), **`Hybrid G-Buffer Deferred (4-MRT + Reversed-Z + Camera-Relative + Hi-Z GPU-Driven Indirect Draw + Bindless + MaterialData SSBO) + Slang 서피스 아키타입 전체 + Deferred Decal + Screen-Space GTAO/SSR/SSGI + 동적 큐브맵 IBL + Compute Bruneton Atmosphere/Sky + Froxel Volumetrics + Compute FFT Ocean/통합 Water·Waterfall + Dual-Res TAAU+RCAS(`RenderUpscaler`) + Bokeh DoF/Motion Blur/CoD Tent Bloom/God-Rays/AgX·ACES+32³ LUT/Outline/16-Bit Retro + Forward Translucent`** (`VK_KHR_ray_query`/`DDGI-lite`/`3DGS` 선택 슬롯), `StoneAge` 진화형 NPC AI 6대 서브시스템(범용화, `wardrobe` 제외), 5장르(`RPG/FPS/RTS/2D/Flight`) 공통 규약
- **ADR-009:** 확장성 & 런타임 동적 재구성 — 고정 8페이즈 `SimPlugin`/`SimSchedule`, `BehaviorRegistry` 전략 핫스왑, 선언형 `RenderFeature` 노드, 세대 캐시형 `TuningParam<T>` (`dlopen` 미채택)
- **ADR-010:** 3계층 스트리밍 캐시(`L3 Disk CAS` ↔ `L2 Epoch 취소·예측 큐` ↔ `L1 gpu-allocator VRAM + Mip-Tail-First DDS`) + 4-Lane 로딩(바닥 안전 락 포함) + 무튀김 LOD(`SSE ±10%`, `STBN` 디더 크로스페이드, `CDLOD` 모핑, `meshopt` `LOD0..3`/`HLOD`/Octahedral Impostor)
- **ADR-011:** AI 자가 검증 · 감각/재미 텔레메트리 · 시간 여행 디버깅 — Black-Box `FlightRecorder` 링버퍼 & `replay-debug` 1틱 Diff, `TemporalFilmstrip`(`3×4` 시트 PNG + 2D `EntityId` BBox JSON + 디버그 AOV), `ImpactSync`(±16~33ms)/`LocomotionFeel`(`foot_skate`), `PersonaPlaytestBot` & `FunProxyReport`(Action Entropy, Tension Wave, 불합리함 검출)
- **ADR-012:** 에셋 레이어 오버레이 & 레이어 고정 Blender 익스포트 — `asset_layer.json` 기반 무복사 `[game, engine]` 스택, `allowed_overrides` 허용 목록 검증, 배포 시점 `PakBuilder::build_from_vfs` 병합, `blender_addon_v2/asset_layer.py` 소유 레이어 내부 익스포트 격리 (엔진 기본 에셋은 `assets/<domain>/engine/...` 네임스페이스 유지, 다른 레이어로 복사/익스포트 금지)
- **ADR-013:** 폐루프 프로시저럴 오디오 파이프라인 — `supercollider-mcp`는 Stage 0(오디션/프로토타이핑) 전용이며, 최종 진실 원천은 `SC_OUT_WAV`/`SC_PARAMS_JSON` 계약의 `.scd` NRT 레시피입니다. 모든 오디오 뱅크는 `ubuntunux_asset_manager/tools/audio/sc_pipeline.py bank`(SC NRT → Python Critic → `.scd` 전용 수정 → 레벨 보존 `polish_audio` → Rust `cook-audio` LUFS/OGG/`.bank` → Stage 4b 사후 코덱 감사) 및 `ubuntunux_asset_manager/tools/audio/audit_audio.py`를 통과해야 하며, `--allow-tonal`은 `vocal`/`ui`에만 허용하고 3D 원샷 SFX는 드라이(dry) 출력을 유지합니다.
- **ADR-014:** 범용 게임플레이 프레임워크 분리 & 프로덕션 런타임 파이프라인 — 특정 게임 전용 로직(라이프심/종족 하드코딩/고유 전투 공식) 엔진 유입 금지(`sim_kits` 내 `wardrobe` 제거), Layer 1 고정 틱 결정론 스켈레탈 애니메이션(`sim_kits::anim`), 분리형 공유/리타게팅 `.gltf` 애니메이션 클립(+단일 파일 내장 겸용) 및 실제 Blender 계층 익스포트(`blender_addon_v2`), `.scene`/`.model`/`.matinst`/`.fx`/`.scenario` 런타임 로더.
