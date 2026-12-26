# ubuntunux-engine

차기작에 즉시 투입 가능한 **AI-Native Rust 3D 게임 엔진 & MCP 리소스 제작 파이프라인** 워크스페이스입니다.

`RustEngine3D`(~6.7만 줄)와 `StoneAge`(~17.5만 줄)에 축적된 핵심 자산을 선별 이식하되, `static mut` 전역 포인터·라이프타임(`'a`) 전염·GPU-로직 결합을 제거하고 **결정론적 `SimWorld` + `kit_physics`(`rapier3d`) + 선언적 RenderGraph + Slang 셰이더 + MCP 닫힌 루프**로 재설계했습니다.

> **업스트림 동기화 원칙:** `RustEngine3D`와 `StoneAge`는 계속 변경되므로, 기능을 옮겨올 때마다 [AGENTS.md](AGENTS.md)의 **Pre-Port Upstream Re-Audit 게이트**에 따라 최신 커밋을 재분석하고 설계/구현 계획 문서를 먼저 갱신합니다. (기준선 `2026-12-27`: `RustEngine3D @ aa6dab0`, `StoneAge @ 3b7015cf`)

## 핵심 설계 축

- **Dual Closed-Loop:**
  - **리소스 팩토리 루프 (`engine_cli mcp-asset`):** `blender-mcp`, `supercollider-mcp`, PBR/DDS·Slang 쿠커가 JSON 진단(`Diagnostic`), `--impact` 드라이런, 원클릭 롤백을 반환합니다.
  - **시뮬레이션·렌더 루프 (`engine_bridge`):** GPU 없이 도는 결정론적 `SimWorld`와 오프스크린 Vulkan 1.3 캡처/GPU ms 텔레메트리를 결합합니다.
- **Zero Lifetime Infection & `#![forbid(unsafe_code)]`:** 모든 참조는 강타입 Generational Handle(`Handle<T>`, `EntityId`, `WidgetId`)과 128-bit BLAKE3 `AssetGuid`로 통일합니다.
- **World-as-Value (`hecs` + `slotmap`):** `SimWorld`는 복제·스냅샷·드라이런·원클릭 롤백·`BLAKE3` 상태 해시를 기본 지원하며, Layer 0/1 크레이트는 GPU/윈도우/오디오/IO 의존성 0%를 유지합니다.
- **Slang-First Shader Pipeline:** `*.slang` → `slangc` → SPIR-V + `spirq` 리플렉션으로 바인딩과 PushConstant(`≤ 128B`) 정합성을 빌드 시점에 강제합니다.
- **Pure-Rust Audio Stack:** Layer 2 `engine_audio`는 외부 `SDL2_mixer` DLL 없이 `kira`/`cpal` 기반 순수 Rust 오디오 그래프를 사용합니다.

## 문서

- [아키텍처 설계서 (`docs/ARCHITECTURE.md`)](docs/ARCHITECTURE.md) — 이중 닫힌 루프, 6대 핵심 불변식, ADR-001~005, 4계층 크레이트 토폴로지, 기존 코드베이스 이식 매핑, 핵심 데이터 경계 규격
- [상세 구현 계획서 (`docs/IMPLEMENTATION_PLAN.md`)](docs/IMPLEMENTATION_PLAN.md) — Core MVP 5대 축, Phase 0-A ~ Phase 6 작업 항목, Slang/Vulkan/MCP 파이프라인, 자동화 완료 검증 게이트

## 현재 워크스페이스 구조 (Phase 0-A)

```text
ubuntunux-engine/
├── Cargo.toml
├── clippy.toml
├── rustfmt.toml
├── docs/
│   ├── ARCHITECTURE.md
│   └── IMPLEMENTATION_PLAN.md
└── crates/
    ├── core_ids/       # Layer 0: Handle<T>, HandleAllocator, HandleArena, AssetGuid
    ├── core_math/      # Layer 0: LH Y-Up, intrinsic Y-Z-X Euler, Reversed-Z, Aabb/Obb, SeededRng
    ├── core_schema/    # Layer 0: EngineCommand, EngineQuery, Diagnostic, Tuning, RenderFramePacket
    ├── sim_world/      # Layer 1: hecs + slotmap + ComponentRegistry 결정론적 SimWorld
    └── engine_cli/     # Layer 3: dump-schemas, headless-sim, inspect-fixtures
```

## 빠른 시작

```bash
# 포맷 · 린트 · 전체 테스트
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 코드 기반 JSON Schema 덤프
cargo run -p engine_cli -- dump-schemas

# 결정론적 헤드리스 시뮬레이션 (50 액터 × 10,000 틱 + 쌍둥이/롤백/드라이런 검증)
cargo run --release -p engine_cli -- headless-sim --actors 50 --ticks 10000 --verify-determinism

# StoneAge 리소스 픽스처 읽기 전용 스캔
cargo run -p engine_cli -- inspect-fixtures --resources-dir /mnt/Workspace/StoneAge/resources
```

## 라이선스

BSD 2-Clause License — [LICENSE](LICENSE)
