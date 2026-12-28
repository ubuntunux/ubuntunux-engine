#!/usr/bin/env python3
"""Integrated verification runner for ubuntunux-engine with timestamped tmp/ archiving."""

from __future__ import annotations

import argparse
from dataclasses import asdict, dataclass
import json
from pathlib import Path
import subprocess
import sys
import time
from typing import Dict, List, Optional, Tuple

SCRIPT_DIR = Path(__file__).resolve().parent
ENGINE_ROOT = SCRIPT_DIR.parent
ASSET_MANAGER_ROOT = ENGINE_ROOT / "ubuntunux_asset_manager"
DEFAULT_TMP_ROOT = ENGINE_ROOT / "tmp"

ASSET_MANAGER_TOOLS = ASSET_MANAGER_ROOT / "tools"
if str(ASSET_MANAGER_TOOLS) not in sys.path:
    sys.path.insert(0, str(ASSET_MANAGER_TOOLS))

import cleanup_tmp_runs as retention  # noqa: E402


@dataclass
class StepResult:
    name: str
    command: List[str]
    cwd: str
    exit_code: int
    elapsed_ms: float
    log_path: str
    ok: bool


def detect_assets_root() -> Path:
    parent = ENGINE_ROOT.parent
    if (parent / "assets" / "audio" / "hammer_impact.bank").is_file():
        return parent
    return ENGINE_ROOT


def run_step(
    name: str,
    cmd: List[str],
    cwd: Path,
    logs_dir: Path,
    stdout_file: Optional[Path] = None,
) -> StepResult:
    logs_dir.mkdir(parents=True, exist_ok=True)
    log_path = logs_dir / f"{name}.log"
    t0 = time.monotonic()
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )
    elapsed_ms = (time.monotonic() - t0) * 1000.0
    combined = proc.stdout
    if proc.stderr:
        combined = f"{combined}\n--- STDERR ---\n{proc.stderr}" if combined else proc.stderr
    log_path.write_text(combined, encoding="utf-8")
    if stdout_file is not None:
        stdout_file.parent.mkdir(parents=True, exist_ok=True)
        stdout_file.write_text(proc.stdout, encoding="utf-8")
    ok = proc.returncode == 0
    status = "PASS" if ok else f"FAIL(exit={proc.returncode})"
    print(f"[{status}] {name} ({elapsed_ms:.1f} ms)", flush=True)
    if not ok:
        tail = "\n".join(combined.splitlines()[-25:])
        if tail:
            print(tail, flush=True)
    return StepResult(
        name=name,
        command=cmd,
        cwd=str(cwd),
        exit_code=proc.returncode,
        elapsed_ms=round(elapsed_ms, 2),
        log_path=str(log_path),
        ok=ok,
    )


def build_steps(
    profile: str,
    run_dir: Path,
    include_static: bool,
    force_build: bool,
) -> List[Tuple[str, List[str], Path, Optional[Path]]]:
    steps: List[Tuple[str, List[str], Path, Optional[Path]]] = []
    engine_cli = ENGINE_ROOT / "target" / "release" / "engine_cli"
    game_next = ENGINE_ROOT / "target" / "release" / "game_next"
    forge_cli = ASSET_MANAGER_ROOT / "target" / "release" / "forge_cli"
    assets_root = detect_assets_root()

    if include_static:
        steps.extend(
            [
                ("engine_fmt", ["cargo", "fmt", "--all", "--", "--check"], ENGINE_ROOT, None),
                (
                    "engine_clippy",
                    ["cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"],
                    ENGINE_ROOT,
                    None,
                ),
                ("engine_test", ["cargo", "test", "--workspace"], ENGINE_ROOT, None),
            ]
        )

    need_engine_build = force_build or not (engine_cli.is_file() and game_next.is_file())
    need_forge_build = force_build or not forge_cli.is_file()
    if need_engine_build:
        steps.append(
            ("engine_build_release", ["cargo", "build", "--release", "--workspace"], ENGINE_ROOT, None)
        )
    if need_forge_build:
        steps.append(
            (
                "forge_build_release",
                ["cargo", "build", "--release", "-p", "forge_cli"],
                ASSET_MANAGER_ROOT,
                None,
            )
        )

    steps.extend(
        [
            (
                "asset_layers",
                [
                    str(engine_cli),
                    "asset-layers",
                    "--project-root",
                    str(ENGINE_ROOT),
                    "--strict",
                    "--resolve",
                    "assets/meshes/engine/unit_cube.gltf",
                ],
                ENGINE_ROOT,
                run_dir / "asset_layers.json",
            ),
            (
                "blender_addon_unittest",
                [
                    sys.executable,
                    "-m",
                    "unittest",
                    "discover",
                    "-s",
                    "blender_addon_v2/tests",
                    "-t",
                    ".",
                ],
                ASSET_MANAGER_ROOT,
                None,
            ),
            (
                "audio_dsp_unittest",
                [
                    sys.executable,
                    "-m",
                    "unittest",
                    "discover",
                    "-s",
                    "tools/audio/tests",
                    "-t",
                    "tools/audio",
                ],
                ASSET_MANAGER_ROOT,
                None,
            ),
            (
                "check_shaders",
                [
                    str(engine_cli),
                    "check-shaders",
                    "--shaders-dir",
                    str(ASSET_MANAGER_ROOT / "shaders"),
                ],
                ENGINE_ROOT,
                run_dir / "check_shaders.json",
            ),
            (
                "livelink_test",
                [str(engine_cli), "livelink-test"],
                ENGINE_ROOT,
                run_dir / "livelink.json",
            ),
            (
                "forge_verify_golden",
                [str(forge_cli), "verify-golden", "--spec-dir", "spec"],
                ASSET_MANAGER_ROOT,
                run_dir / "forge_golden.json",
            ),
            (
                "verify_cross_lang",
                [
                    sys.executable,
                    str(ASSET_MANAGER_ROOT / "spec" / "verify_cross_lang.py"),
                    "--spec-dir",
                    "spec",
                ],
                ASSET_MANAGER_ROOT,
                run_dir / "cross_lang.json",
            ),
        ]
    )

    if profile == "full":
        steps.extend(
            [
                (
                    "phase5_verify",
                    [
                        str(engine_cli),
                        "phase5-verify",
                        "--assets-root",
                        str(assets_root),
                        "--out-dir",
                        str(run_dir / "p5_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase5_verify.json",
                ),
                (
                    "phase7a_verify",
                    [
                        str(engine_cli),
                        "phase7a-verify",
                        "--out-dir",
                        str(run_dir / "p7a_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase7a_verify.json",
                ),
                (
                    "phase7b_verify",
                    [
                        str(engine_cli),
                        "phase7b-verify",
                        "--out-dir",
                        str(run_dir / "p7b_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase7b_verify.json",
                ),
                (
                    "phase7c_verify",
                    [
                        str(engine_cli),
                        "phase7c-verify",
                        "--out-dir",
                        str(run_dir / "p7c_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase7c_verify.json",
                ),
                (
                    "phase7d_verify",
                    [
                        str(engine_cli),
                        "phase7d-verify",
                        "--out-dir",
                        str(run_dir / "p7d_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase7d_verify.json",
                ),
                (
                    "phase7e_verify",
                    [
                        str(engine_cli),
                        "phase7e-verify",
                        "--out-dir",
                        str(run_dir / "p7e_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase7e_verify.json",
                ),
                (
                    "phase7f_verify",
                    [
                        str(engine_cli),
                        "phase7f-verify",
                        "--out-dir",
                        str(run_dir / "p7f_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase7f_verify.json",
                ),
                (
                    "phase8a_verify",
                    [
                        str(engine_cli),
                        "phase8a-verify",
                        "--out-dir",
                        str(run_dir / "p8a_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase8a_verify.json",
                ),
                (
                    "phase8b_verify",
                    [
                        str(engine_cli),
                        "phase8b-verify",
                        "--out-dir",
                        str(run_dir / "p8b_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase8b_verify.json",
                ),
                (
                    "phase8c_verify",
                    [
                        str(engine_cli),
                        "phase8c-verify",
                        "--out-dir",
                        str(run_dir / "p8c_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase8c_verify.json",
                ),
                (
                    "phase9a_verify",
                    [
                        str(engine_cli),
                        "phase9a-verify",
                        "--out-dir",
                        str(run_dir / "p9a_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase9a_verify.json",
                ),
                (
                    "phase9b_verify",
                    [
                        str(engine_cli),
                        "phase9b-verify",
                        "--out-dir",
                        str(run_dir / "p9b_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase9b_verify.json",
                ),
                (
                    "phase9c_verify",
                    [
                        str(engine_cli),
                        "phase9c-verify",
                        "--out-dir",
                        str(run_dir / "p9c_engine"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "phase9c_verify.json",
                ),
                (
                    "studio_self_test",
                    [
                        str(engine_cli),
                        "studio",
                        "--project-root",
                        str(assets_root),
                        "--out-html",
                        str(run_dir / "studio.html"),
                        "--self-test",
                    ],
                    ENGINE_ROOT,
                    run_dir / "studio_test.json",
                ),
                (
                    "sc_pipeline_self_test",
                    [
                        sys.executable,
                        str(ASSET_MANAGER_ROOT / "tools" / "audio" / "sc_pipeline.py"),
                        "--self-test",
                    ],
                    ASSET_MANAGER_ROOT,
                    None,
                ),
                (
                    "game_next_verify_e2e",
                    [
                        str(game_next),
                        "verify-e2e",
                        "--out-dir",
                        str(run_dir / "game_next"),
                    ],
                    ENGINE_ROOT,
                    run_dir / "game_next_e2e.json",
                ),
            ]
        )

    return steps


def run_self_test() -> int:
    retention.run_self_test()
    fake_dir = ENGINE_ROOT / "tmp" / "20261227_000000_selftest"
    quick_names = [s[0] for s in build_steps("quick", fake_dir, False, False)]
    full_names = [s[0] for s in build_steps("full", fake_dir, True, True)]
    assert "check_shaders" in quick_names and "verify_cross_lang" in quick_names, quick_names
    assert "asset_layers" in quick_names and "blender_addon_unittest" in quick_names, quick_names
    assert "audio_dsp_unittest" in quick_names and "sc_pipeline_self_test" not in quick_names, quick_names
    assert "phase5_verify" not in quick_names, quick_names
    assert "engine_fmt" in full_names and "game_next_verify_e2e" in full_names, full_names
    assert "audio_dsp_unittest" in full_names and "sc_pipeline_self_test" in full_names, full_names
    print("OK: verify_engine self-test passed.")
    return 0


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run ubuntunux-engine checks and store timestamped artifacts under tmp/."
    )
    parser.add_argument(
        "--profile",
        choices=("quick", "full"),
        default="full",
        help="Verification profile to run (default: full)",
    )
    parser.add_argument("--build", action="store_true", help="Force release build before running")
    parser.add_argument(
        "--static",
        action="store_true",
        help="Run fmt, clippy -D warnings, and cargo test before runtime checks",
    )
    parser.add_argument("--tag", default=None, help="Run directory tag (default: profile name)")
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=None,
        help="Override output directory (default: tmp/<YYYYMMDD_HHMMSS>_<tag>)",
    )
    parser.add_argument(
        "--cleanup",
        action="store_true",
        help="Clean up old tmp/ runs and exit",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Preview deletions when used with --cleanup",
    )
    parser.add_argument(
        "--no-cleanup",
        action="store_true",
        help="Skip automatic cleanup of old tmp/ runs",
    )
    parser.add_argument(
        "--max-runs",
        type=int,
        default=retention.DEFAULT_MAX_RUNS,
        help=f"Max tmp/ runs to keep (default: {retention.DEFAULT_MAX_RUNS})",
    )
    parser.add_argument(
        "--max-tmp-mb",
        type=float,
        default=retention.DEFAULT_MAX_MB,
        help=f"Max tmp/ size in MB (default: {retention.DEFAULT_MAX_MB})",
    )
    parser.add_argument(
        "--max-tmp-days",
        type=float,
        default=retention.DEFAULT_MAX_AGE_DAYS,
        help=f"Max tmp/ age in days (default: {retention.DEFAULT_MAX_AGE_DAYS})",
    )
    parser.add_argument(
        "--min-keep",
        type=int,
        default=retention.DEFAULT_MIN_KEEP,
        help=f"Minimum tmp/ runs to always keep (default: {retention.DEFAULT_MIN_KEEP})",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Validate retention engine and runner step definitions",
    )
    return parser.parse_args()


def main() -> int:
    args = parse_args()

    if args.self_test:
        return run_self_test()

    if args.cleanup:
        res = retention.cleanup_tmp_runs(
            tmp_root=DEFAULT_TMP_ROOT,
            max_runs=args.max_runs,
            max_mb=args.max_tmp_mb,
            max_age_days=args.max_tmp_days,
            min_keep=args.min_keep,
            dry_run=args.dry_run,
        )
        print(retention.format_cleanup_summary(res))
        for item in res["removed"]:
            print(f"  - {item['name']} ({retention.format_mb(item['bytes'])}, reason={item['reason']})")
        return 0

    tag = args.tag or args.profile
    is_managed_tmp = args.out_dir is None
    if is_managed_tmp:
        run_dir = retention.create_timestamped_run_dir(DEFAULT_TMP_ROOT, tag)
    else:
        run_dir = args.out_dir.resolve()
        run_dir.mkdir(parents=True, exist_ok=True)

    logs_dir = run_dir / "logs"
    steps = build_steps(args.profile, run_dir, args.static, args.build)
    results: List[StepResult] = []
    cleanup_result: Optional[Dict[str, object]] = None
    t_start = time.monotonic()

    print(f"[VerifyEngine] profile={args.profile} out_dir={run_dir}", flush=True)
    try:
        for name, cmd, cwd, stdout_file in steps:
            res = run_step(name, cmd, cwd, logs_dir, stdout_file)
            results.append(res)
            if not res.ok:
                break
    finally:
        if is_managed_tmp and not args.no_cleanup:
            cleanup_result = retention.cleanup_tmp_runs(
                tmp_root=DEFAULT_TMP_ROOT,
                max_runs=args.max_runs,
                max_mb=args.max_tmp_mb,
                max_age_days=args.max_tmp_days,
                min_keep=args.min_keep,
                exclude_names={run_dir.name},
            )
            if cleanup_result["removed"]:
                print(retention.format_cleanup_summary(cleanup_result), flush=True)

        total_ms = round((time.monotonic() - t_start) * 1000.0, 2)
        all_ok = len(results) == len(steps) and all(r.ok for r in results)
        summary = {
            "repo": "ubuntunux-engine",
            "profile": args.profile,
            "run_dir": str(run_dir),
            "passed": all_ok,
            "steps_executed": len(results),
            "steps_total": len(steps),
            "total_elapsed_ms": total_ms,
            "steps": [asdict(r) for r in results],
            "cleanup": cleanup_result,
        }
        (run_dir / "summary.json").write_text(
            json.dumps(summary, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )
        print(
            f"[VerifyEngine] {'PASS' if all_ok else 'FAIL'} "
            f"({len(results)}/{len(steps)} steps, {total_ms:.1f} ms) -> {run_dir / 'summary.json'}",
            flush=True,
        )

    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
