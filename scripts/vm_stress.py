#!/usr/bin/env python3
"""Multi-iteration, multi-seed VM stress orchestrator for AluminOS.

Runs valid OS workloads through the shared `scripts/remote.sh` runner without
changing kernel composition or building workload-specific images. Writes all
run artifacts, summaries, and preserved failure captures under ignored
`target/stress/`.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass, field
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
MACHINES_PATH = ROOT / "scripts" / "machines.json"
REMOTE_SH = ROOT / "scripts" / "remote.sh"

FAILURE_MARKERS = (
    "AluminOS: kernel panic at ",
    "panicked at ",
    "AluminOS: TEST FAIL",
    "VERIFICATION FAILED:",
    "UNEXPECTED ERROR:",
    "TimeoutError:",
    "RuntimeError:",
    "ValueError:",
)


@dataclass(frozen=True)
class StressCase:
    id: str
    suite: str
    description: str
    timeout: int = 120
    action: str = "run"
    application: str = "browser"
    env: dict[str, str] = field(default_factory=dict)
    seeded: bool = False
    journal_peer: bool = False
    arches: tuple[str, ...] = ("aarch64", "x86_64")
    in_quick: bool = False


CASES: tuple[StressCase, ...] = (
    # --- SMP & Scheduler ---
    StressCase(
        id="smp-scheduler",
        suite="smp",
        description="Multi-CPU scheduler preemption, wait/wake, and migration isolation",
        timeout=120,
        env={"ALUMINOS_DIAGNOSTIC": "smp-scheduler"},
        in_quick=True,
    ),
    StressCase(
        id="smp-deadlines",
        suite="smp",
        description="SMP timer deadline precision and wakeup arbitration (600,000 samples)",
        timeout=1260,
        env={"ALUMINOS_DIAGNOSTIC": "smp-deadlines"},
    ),
    StressCase(
        id="smp-memory",
        suite="smp",
        description="Cross-CPU TLB shootdown, mapping, and retirement stress",
        timeout=120,
        env={"ALUMINOS_DIAGNOSTIC": "smp-memory"},
        in_quick=True,
    ),
    StressCase(
        id="smp-runtime",
        suite="smp",
        description="Cross-home runtime spawn, transfer, and retirement",
        timeout=120,
        env={"ALUMINOS_DIAGNOSTIC": "smp-runtime"},
        in_quick=True,
    ),
    StressCase(
        id="smp-foreign",
        suite="smp",
        description="Foreign worker context + HTTPS + QMP input concurrency",
        timeout=180,
        env={"ALUMINOS_DIAGNOSTIC": "smp-foreign"},
    ),
    StressCase(
        id="smp-browser-owner",
        suite="smp",
        description="SMP browser owner + HTTPS + persistent root verification",
        timeout=240,
        env={"ALUMINOS_DIAGNOSTIC": "smp-browser-owner"},
    ),
    StressCase(
        id="smp-http-stress",
        suite="smp",
        description="10,000 TLS requests + concurrent ext4 SMP read diagnostic",
        timeout=900,
        env={"ALUMINOS_DIAGNOSTIC": "smp-http-stress"},
    ),
    StressCase(
        id="smp-topology",
        suite="smp",
        description="SMP CPU topology and bringup verification",
        timeout=120,
        env={"ALUMINOS_DIAGNOSTIC": "smp-topology"},
    ),
    StressCase(
        id="smp-personality",
        suite="smp",
        description="Personality threading and TLS under SMP",
        timeout=120,
        env={"ALUMINOS_DIAGNOSTIC": "smp-personality"},
    ),
    # --- Filesystem & Crash-Replay ---
    StressCase(
        id="ext4-read",
        suite="fs",
        description="ext4 read integrity fixture",
        timeout=120,
        env={"ALUMINOS_DIAGNOSTIC": "ext4-read"},
        in_quick=True,
    ),
    StressCase(
        id="ext4-replay",
        suite="fs",
        description="ext4 JBD2 journal crash-replay recovery fixture",
        timeout=120,
        env={"ALUMINOS_DIAGNOSTIC": "ext4-replay"},
        in_quick=True,
    ),
    StressCase(
        id="ext4-namespace",
        suite="fs",
        description="ext4 two-boot create/reopen namespace mutation + fsck oracle",
        timeout=180,
        env={"ALUMINOS_DIAGNOSTIC": "ext4-namespace"},
        in_quick=True,
    ),
    StressCase(
        id="ext4-read-diagnostic",
        suite="fs",
        description="Shared-root dual SMP ext4 read clients + browser + clean shutdown + fsck",
        timeout=180,
        env={"ALUMINOS_EXT4_READ_DIAGNOSTIC": "1"},
        in_quick=True,
    ),
    StressCase(
        id="block-timeout",
        suite="fs",
        description="Virtio block device timeout fault handling",
        timeout=120,
        env={"ALUMINOS_DIAGNOSTIC": "block-timeout"},
    ),
    StressCase(
        id="profile-ext4",
        suite="fs",
        description="Multi-boot persistent browser profile isolation on ext4",
        timeout=240,
        env={"ALUMINOS_DIAGNOSTIC": "profile-ext4"},
    ),
    # --- Compositor & Browser ---
    StressCase(
        id="browser",
        suite="compositor",
        description="Full desktop + DerpBird startup + interaction + Ctrl+Alt+Delete clean shutdown",
        timeout=180,
        in_quick=True,
    ),
    StressCase(
        id="browser-seeded",
        suite="compositor",
        description="Seeded desktop interleavings: input bursts, concurrent journal/status, foreground CPU hold, reboot",
        timeout=240,
        seeded=True,
        journal_peer=True,
        in_quick=True,
    ),
    StressCase(
        id="display",
        suite="compositor",
        description="Fenced display panels + screendump verification",
        timeout=180,
        env={"ALUMINOS_DIAGNOSTIC": "display"},
    ),
    StressCase(
        id="gpu",
        suite="compositor",
        description="Virtio GPU mode switching + VNC verification",
        timeout=180,
        env={"ALUMINOS_DIAGNOSTIC": "gpu"},
    ),
    StressCase(
        id="input",
        suite="compositor",
        description="Keyboard/pointer virtqueue dispatch + window drag/resize",
        timeout=180,
        env={"ALUMINOS_DIAGNOSTIC": "input"},
    ),
    StressCase(
        id="derpbird-engine",
        suite="compositor",
        description="DerpBird engine checks: WebContent restart, split view, download, blocking, movie audio",
        timeout=240,
        env={"ALUMINOS_DIAGNOSTIC": "derpbird-engine"},
    ),
    # --- Lifecycle & Recovery ---
    StressCase(
        id="component-restart",
        suite="lifecycle",
        description="Component unwind/restart heap accounting over 2 cycles",
        timeout=180,
        env={"ALUMINOS_DIAGNOSTIC": "component-restart"},
        in_quick=True,
    ),
    StressCase(
        id="worker-panic",
        suite="lifecycle",
        description="Worker panic containment and clean desktop shutdown",
        timeout=180,
        env={"ALUMINOS_DIAGNOSTIC": "worker-panic"},
    ),
    StressCase(
        id="threads",
        suite="lifecycle",
        description="Native multithreading lifecycle inside system image",
        timeout=180,
        env={"ALUMINOS_DIAGNOSTIC": "threads"},
    ),
    StressCase(
        id="boot-reboot",
        suite="lifecycle",
        description="Pre-application network control + clean guest reboot (x86_64 Q35 virtio only)",
        timeout=180,
        application="boot-reboot",
        journal_peer=True,
        arches=("x86_64",),
    ),
    StressCase(
        id="boot-recovery",
        suite="lifecycle",
        description="Missing-root recovery journal + reboot + force-reset (x86_64 Q35 virtio only)",
        timeout=180,
        application="boot-recovery",
        journal_peer=True,
        arches=("x86_64",),
    ),
    StressCase(
        id="boot-watchdog",
        suite="lifecycle",
        description="Trial lease watchdog reset on link loss (x86_64 Q35 virtio only)",
        timeout=180,
        application="boot-watchdog",
        journal_peer=True,
        arches=("x86_64",),
    ),
)

CASE_MAP = {case.id: case for case in CASES}
SUITES = ("all", "smp", "fs", "compositor", "lifecycle", "quick")


def load_machines() -> dict[str, dict[str, str]]:
    return json.loads(MACHINES_PATH.read_text())


def select_cases(suite: str, explicit: str | None) -> list[StressCase]:
    if explicit:
        selected: list[StressCase] = []
        for raw in explicit.split(","):
            name = raw.strip()
            if not name:
                continue
            if name not in CASE_MAP:
                raise ValueError(f"Unknown case {name!r}. Valid cases: {', '.join(CASE_MAP)}")
            selected.append(CASE_MAP[name])
        if not selected:
            raise ValueError("No cases selected")
        return selected
    if suite == "all":
        return list(CASES)
    if suite == "quick":
        return [c for c in CASES if c.in_quick]
    return [c for c in CASES if c.suite == suite]


def parse_seeds(seeds_arg: str | None, iterations: int) -> list[int]:
    if not seeds_arg:
        return [1001 + i * 1009 for i in range(iterations)]
    parsed = []
    for part in seeds_arg.split(","):
        text = part.strip()
        if not text:
            continue
        parsed.append(int(text, 0))
    if not parsed:
        raise ValueError("--seeds produced an empty list")
    return parsed


def build_command(
    case: StressCase,
    machine: str,
    arch: str,
    timeout: int,
    seed: int | None,
    port: int,
) -> tuple[list[str], dict[str, str]]:
    argv = [str(REMOTE_SH), case.action, "--machine", machine]
    if case.action == "run":
        argv += ["--case", case.application, "--timeout", str(timeout)]
        if arch == "x86_64" and case.application in ("boot-reboot", "boot-recovery", "boot-watchdog"):
            argv += ["--gpu", "virtio"]
        if case.journal_peer:
            argv += ["--journal-peer", f"127.0.0.1:{port}"]
        if case.seeded and seed is not None:
            argv += ["--stress-seed", str(seed)]
    return argv, dict(case.env)


def format_reproducer(argv: list[str], env_overrides: dict[str, str]) -> str:
    rel_argv = list(argv)
    if rel_argv and Path(rel_argv[0]) == REMOTE_SH:
        rel_argv[0] = "scripts/remote.sh"
    prefix = " ".join(f"{k}={v}" for k, v in sorted(env_overrides.items()))
    cmd = " ".join(rel_argv)
    return f"{prefix} {cmd}".strip()


def read_latest_evidence(runner: str) -> tuple[Path | None, dict[str, Any] | None]:
    latest = ROOT / "target" / "remote-evidence" / runner / "latest.json"
    if not latest.is_file():
        return None, None
    try:
        data = json.loads(latest.read_text())
    except (OSError, json.JSONDecodeError):
        return None, None
    evidence = Path(data["evidence"]) if "evidence" in data else None
    return evidence, data


def extract_failure_line(evidence_dir: Path | None) -> str | None:
    if evidence_dir is None or not evidence_dir.is_dir():
        return None
    for fstate in sorted(evidence_dir.glob("logs/run-*/failure-state.json")):
        try:
            data = json.loads(fstate.read_text())
            if data.get("error"):
                return str(data["error"])
        except (OSError, json.JSONDecodeError):
            pass
    for serial in sorted(evidence_dir.glob("logs/run-*/serial.log")):
        try:
            for line in serial.read_text(errors="replace").splitlines():
                if any(marker in line for marker in FAILURE_MARKERS):
                    return line.strip()
        except OSError:
            pass
    session = evidence_dir / "session.log"
    if session.is_file():
        for line in reversed(session.read_text(errors="replace").splitlines()):
            if any(marker in line for marker in FAILURE_MARKERS) or "CalledProcessError" in line:
                return line.strip()
    return None


def parse_evidence_dir_from_output(output: str) -> Path | None:
    matches = re.findall(r"^Evidence:\s+(\S+)", output, flags=re.MULTILINE)
    if not matches:
        return None
    candidate = Path(matches[-1])
    return candidate if candidate.is_dir() else None


def collect_outcome_summary(evidence_dir: Path | None) -> dict[str, Any]:
    info: dict[str, Any] = {}
    if evidence_dir is None or not evidence_dir.is_dir():
        return info
    summary_json = evidence_dir / "summary.json"
    if summary_json.is_file():
        try:
            data = json.loads(summary_json.read_text())
            info["remote_directory"] = data.get("remote_directory")
            info["summary_exit_code"] = data.get("exit_code")
        except (OSError, json.JSONDecodeError):
            pass
    outcomes = sorted(evidence_dir.glob("logs/run-*/outcome.json"))
    if outcomes:
        try:
            outcome = json.loads(outcomes[-1].read_text())
            for key in (
                "success",
                "shutdown",
                "root_verified",
                "ext4_smp_clients_verified",
                "desktop_reboot",
                "guest_exit_status",
                "error",
            ):
                if key in outcome:
                    info[key] = outcome[key]
        except (OSError, json.JSONDecodeError):
            pass
    return info


def preserve_failure_artifacts(evidence_dir: Path | None, dest: Path, stdout_text: str) -> str:
    dest.mkdir(parents=True, exist_ok=True)
    (dest / "runner-stdout.log").write_text(stdout_text)
    if evidence_dir is None or not evidence_dir.is_dir():
        return str(dest)
    for name in ("summary.json", "summary.md", "session.log", "spans.jsonl", "exit-status"):
        src = evidence_dir / name
        if src.is_file():
            shutil.copy2(src, dest / name)
    for run_dir in sorted(evidence_dir.glob("logs/run-*")):
        sub = dest / run_dir.name
        sub.mkdir(parents=True, exist_ok=True)
        for name in (
            "outcome.json",
            "failure-state.json",
            "serial.log",
            "serial-events.jsonl",
            "desktop-interleavings.jsonl",
            "virtio-state.json",
            "architecture-metrics.json",
            "qemu.stderr.log",
        ):
            src = run_dir / name
            if src.is_file():
                shutil.copy2(src, sub / name)
    return str(dest)


def render_markdown(report: dict[str, Any]) -> str:
    lines = [
        f"# AluminOS VM Stress Report ({report['run_id']})",
        "",
        f"- Machine: `{report['machine']}` (`{report['arch']}`, runner `{report['runner']}`)",
        f"- Suite: `{report['suite']}` | Iterations: `{report['iterations']}` | Seeds: `{report['seeds']}`",
        f"- Totals: **{report['passed']} PASS**, **{report['failed']} FAIL**, **{report['skipped']} SKIP** (wall: {report['total_wall_seconds']:.1f}s)",
        "",
        "| Case | Iter | Seed | Status | Wall (s) | Root Verified | Detail |",
        "| --- | ---: | ---: | --- | ---: | --- | --- |",
    ]
    for r in report["results"]:
        seed_str = str(r["seed"]) if r["seed"] is not None else "-"
        root_v = str(r.get("outcome", {}).get("root_verified", "-"))
        detail = r.get("failure_line") or r.get("skip_reason") or ""
        detail = detail.replace("|", "/").replace("\n", " ")[:120]
        lines.append(
            f"| `{r['case']}` | {r['iteration']} | {seed_str} | **{r['status']}** | {r['wall_seconds']:.1f} | {root_v} | {detail} |"
        )
    failures = [r for r in report["results"] if r["status"] == "FAIL"]
    if failures:
        lines += ["", "## Failures", ""]
        for r in failures:
            lines += [
                f"### `{r['case']}` (iter {r['iteration']}, seed {r['seed']})",
                f"- Exit code: `{r['exit_code']}`",
                f"- Error: `{r.get('failure_line') or 'see logs'}`",
                f"- Evidence: `{r.get('evidence_dir')}`",
                f"- Preserved capture: `{r.get('failure_capture_dir')}`",
                f"- Reproducer: `{r['reproducer']}`",
                "",
            ]
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--machine", default="spark-3", help="Target machine from scripts/machines.json (default: spark-3)")
    parser.add_argument("--suite", choices=SUITES, default="quick", help="Stress suite to run (default: quick)")
    parser.add_argument("--cases", default=None, help="Comma-separated explicit case IDs (overrides --suite)")
    parser.add_argument("--iterations", type=int, default=2, help="Iterations per case (default: 2)")
    parser.add_argument("--seeds", default=None, help="Comma-separated PRNG seeds for seeded cases")
    parser.add_argument("--timeout-scale", type=float, default=1.0, help="Multiply per-case timeout (default: 1.0)")
    parser.add_argument("--timeout-override", type=int, default=None, help="Override timeout (seconds) for all cases")
    parser.add_argument("--journal-port-base", type=int, default=29400, help="Base localhost port for journal-peer runs")
    parser.add_argument("--build-first", action="store_true", help="Run `scripts/remote.sh build --machine <machine>` before suite")
    parser.add_argument("--stop-on-fail", action="store_true", help="Abort sweep after the first failure")
    parser.add_argument("--output-dir", type=Path, default=None, help="Report output dir (default: target/stress/run-<ns>-<pid>)")
    parser.add_argument("--list-cases", action="store_true", help="List available stress cases and exit")
    parser.add_argument("--dry-run", action="store_true", help="Print planned commands without launching VMs")
    args = parser.parse_args(argv)

    if args.list_cases:
        for c in CASES:
            arches = ",".join(c.arches)
            flags = []
            if c.seeded:
                flags.append("seeded")
            if c.in_quick:
                flags.append("quick")
            flag_s = f" [{','.join(flags)}]" if flags else ""
            print(f"{c.id:22s} suite={c.suite:10s} arch={arches:14s} timeout={c.timeout:3d}s{flag_s}  {c.description}")
        return 0

    if args.iterations < 1:
        parser.error("--iterations must be >= 1")
    if args.timeout_scale <= 0:
        parser.error("--timeout-scale must be > 0")

    machines = load_machines()
    if args.machine not in machines:
        parser.error(f"Unknown machine {args.machine!r}; valid: {', '.join(machines)}")
    machine_cfg = machines[args.machine]
    arch = machine_cfg["arch"]
    runner = machine_cfg["runner"]

    selected = select_cases(args.suite, args.cases)
    seeds = parse_seeds(args.seeds, args.iterations)

    run_id = f"run-{time.time_ns()}-{os.getpid()}"
    output_dir = args.output_dir or (ROOT / "target" / "stress" / run_id)
    if not args.dry_run:
        output_dir.mkdir(parents=True, exist_ok=True)
    results_jsonl = output_dir / "results.jsonl"

    if args.build_first:
        build_cmd = [str(REMOTE_SH), "build", "--machine", args.machine]
        if args.dry_run:
            print("[dry-run] BUILD:", " ".join(build_cmd))
        else:
            print(f"[vm-stress] Building image on {args.machine}...", flush=True)
            subprocess.run(build_cmd, cwd=ROOT, check=True)

    results: list[dict[str, Any]] = []
    sweep_start = time.monotonic()
    port_counter = 0
    aborted = False

    for case in selected:
        if aborted:
            break
        if arch not in case.arches:
            rec = {
                "case": case.id,
                "suite": case.suite,
                "iteration": 0,
                "seed": None,
                "status": "SKIP",
                "skip_reason": f"requires {'/'.join(case.arches)} (machine {args.machine} is {arch})",
                "exit_code": None,
                "wall_seconds": 0.0,
                "reproducer": None,
            }
            results.append(rec)
            print(f"[vm-stress] SKIP {case.id}: {rec['skip_reason']}", flush=True)
            if not args.dry_run:
                with results_jsonl.open("a") as fh:
                    fh.write(json.dumps(rec) + "\n")
            continue

        # For seeded cases with explicit --seeds, run every seed; otherwise run --iterations.
        iter_count = max(args.iterations, len(seeds)) if (case.seeded and args.seeds) else args.iterations
        for it in range(1, iter_count + 1):
            seed = seeds[(it - 1) % len(seeds)] if case.seeded else None
            port = args.journal_port_base + (port_counter % 200)
            port_counter += 1
            base_timeout = args.timeout_override if args.timeout_override is not None else case.timeout
            timeout = max(1, int(round(base_timeout * args.timeout_scale)))
            cmd, env_overrides = build_command(case, args.machine, arch, timeout, seed, port)
            reproducer = format_reproducer(cmd, env_overrides)

            if args.dry_run:
                print(f"[dry-run] {case.id} iter={it} seed={seed}: {reproducer}")
                continue

            print(f"[vm-stress] RUN  {case.id} iter={it}/{iter_count} seed={seed} timeout={timeout}s ...", flush=True)
            before_evidence, _ = read_latest_evidence(runner)
            env = os.environ.copy()
            env.update(env_overrides)
            started = time.monotonic()
            proc = subprocess.run(
                cmd,
                cwd=ROOT,
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
            )
            elapsed = time.monotonic() - started

            evidence_dir = parse_evidence_dir_from_output(proc.stdout)
            if evidence_dir is None:
                after_evidence, _ = read_latest_evidence(runner)
                if after_evidence is not None and after_evidence != before_evidence:
                    evidence_dir = after_evidence

            outcome = collect_outcome_summary(evidence_dir)
            passed = proc.returncode == 0
            status = "PASS" if passed else "FAIL"
            failure_line = None if passed else (extract_failure_line(evidence_dir) or f"exit status {proc.returncode}")
            capture_dir = None
            if not passed:
                tag = f"{case.id}-iter{it}" + (f"-seed{seed}" if seed is not None else "")
                capture_dir = preserve_failure_artifacts(evidence_dir, output_dir / "failures" / tag, proc.stdout)

            rec = {
                "case": case.id,
                "suite": case.suite,
                "iteration": it,
                "seed": seed,
                "status": status,
                "exit_code": proc.returncode,
                "wall_seconds": round(elapsed, 2),
                "evidence_dir": str(evidence_dir) if evidence_dir else None,
                "failure_capture_dir": capture_dir,
                "failure_line": failure_line,
                "outcome": outcome,
                "reproducer": reproducer,
            }
            results.append(rec)
            with results_jsonl.open("a") as fh:
                fh.write(json.dumps(rec) + "\n")
            detail = f" ({failure_line})" if failure_line else ""
            print(f"[vm-stress] {status:4s} {case.id} iter={it}/{iter_count} seed={seed} wall={elapsed:.1f}s{detail}", flush=True)
            if not passed and args.stop_on_fail:
                aborted = True
                break

    if args.dry_run:
        return 0

    total_wall = time.monotonic() - sweep_start
    report = {
        "run_id": run_id,
        "machine": args.machine,
        "arch": arch,
        "runner": runner,
        "suite": args.cases or args.suite,
        "iterations": args.iterations,
        "seeds": seeds,
        "passed": sum(1 for r in results if r["status"] == "PASS"),
        "failed": sum(1 for r in results if r["status"] == "FAIL"),
        "skipped": sum(1 for r in results if r["status"] == "SKIP"),
        "total_wall_seconds": round(total_wall, 2),
        "results": results,
    }
    (output_dir / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    (output_dir / "summary.md").write_text(render_markdown(report))
    print(
        f"[vm-stress] DONE: {report['passed']} PASS, {report['failed']} FAIL, {report['skipped']} SKIP "
        f"in {total_wall:.1f}s -> {output_dir / 'summary.md'}",
        flush=True,
    )
    return 0 if report["failed"] == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
