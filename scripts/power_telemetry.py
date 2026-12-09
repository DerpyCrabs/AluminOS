#!/usr/bin/env python3
"""Collect, summarize, and compare AluminOS power & battery telemetry.

Queries the guest's authenticated remote-control `power` command (cmd 13) over
LAN/Wi-Fi, computes Watts from 32-bit RAPL counters and ACPI battery rate,
Package C-state residencies (PC2/PC6/PC8/PC10), Intel GT RC6 residency, CPU
wakeup rates, and saves raw + derived samples under ignored `target/`.
"""

from __future__ import annotations

import argparse
import json
import math
import statistics
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from remote_control import MonitorPeers  # noqa: E402


def _parse_kv_tokens(tokens: list[str]) -> dict[str, str]:
    out: dict[str, str] = {}
    for tok in tokens:
        if "=" not in tok:
            continue
        k, v = tok.split("=", 1)
        out[k] = v
    return out


def _int(val: str | None, default: int | None = None) -> int | None:
    if val is None:
        return default
    try:
        return int(val, 0)
    except ValueError:
        return default


def _opt_nonneg(val: str | None) -> int | None:
    n = _int(val)
    if n is None or n < 0:
        return None
    return n


def battery_state_label(flags: int | None) -> str:
    if flags is None:
        return "absent"
    parts: list[str] = []
    if flags & 0x1:
        parts.append("discharging")
    if flags & 0x2:
        parts.append("charging")
    if flags & 0x4:
        parts.append("critical")
    return "+".join(parts) if parts else "idle"


def parse_power_payload(text: str, host_ts: float | None = None) -> dict[str, Any]:
    """Parse raw text output from remote_control `power` into a structured dict."""
    sample: dict[str, Any] = {
        "host_ts": host_ts if host_ts is not None else time.time(),
        "monotonic_ms": None,
        "tsc_hz": None,
        "rapl": None,
        "gt": None,
        "display_backlight": None,
        "acpi_power": None,
        "subsystems": None,
        "cpus": {},
    }
    rapl: dict[str, Any] = {}
    cpus: dict[str, dict[str, Any]] = {}

    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        tokens = line.split()
        first = tokens[0]
        kv = _parse_kv_tokens(tokens)

        if "monotonic_ms" in kv:
            sample["monotonic_ms"] = _int(kv.get("monotonic_ms"))

        if "package_energy_ticks" in kv:
            rapl["pkg_energy_ticks"] = _int(kv.get("package_energy_ticks"))
            rapl["energy_unit_exponent"] = _int(kv.get("energy_unit_exponent"), 14)
            rapl["counter_bits"] = _int(kv.get("counter_bits"), 32)
        elif first == "rapl_domains":
            rapl["pp0_energy_ticks"] = _int(kv.get("pp0_energy_ticks"))
            rapl["pp1_energy_ticks"] = _int(kv.get("pp1_energy_ticks"))
            rapl["psys_energy_ticks"] = _int(kv.get("psys_energy_ticks"))
            rapl["pkg_c2"] = _int(kv.get("pkg_c2"))
            rapl["pkg_c6"] = _int(kv.get("pkg_c6"))
            rapl["pkg_c8"] = _int(kv.get("pkg_c8"))
            rapl["pkg_c10"] = _int(kv.get("pkg_c10"))
            if "core_c6" in kv:
                rapl["core_c6"] = _int(kv.get("core_c6"))
            if "core_c7" in kv:
                rapl["core_c7"] = _int(kv.get("core_c7"))
            rapl["pkg_tsc"] = _int(kv.get("pkg_tsc"))
            rapl["pkg_temp_c"] = _int(kv.get("pkg_temp_c"))
            rapl["perf_limit"] = _int(kv.get("perf_limit"))
            rapl["hwp_profile"] = kv.get("hwp_profile")
        elif "tsc_hz" in kv:
            sample["tsc_hz"] = _int(kv.get("tsc_hz"))
        elif first.startswith("cpu="):
            cpu_id = kv.get("cpu")
            if cpu_id is not None:
                entry = cpus.setdefault(cpu_id, {})
                for key in ("hwp_min", "hwp_max", "hwp_desired", "hwp_epp",
                            "generation", "tsc", "aperf", "mperf", "cc6", "cc7"):
                    if key in kv:
                        entry[key] = _int(kv[key])
        elif first == "cpu_idle":
            cpu_id = kv.get("cpu")
            if cpu_id is not None:
                entry = cpus.setdefault(cpu_id, {})
                for key in ("timer_irqs", "ipi_irqs", "idle_entries", "idle_ipis"):
                    if key in kv:
                        entry[key] = _int(kv[key])
        elif "gt_sample_ns" in kv:
            sample["gt"] = {
                "sample_ns": _int(kv.get("gt_sample_ns")),
                "actual_mhz": _int(kv.get("gt_actual_mhz")),
                "requested_mhz": _int(kv.get("gt_requested_mhz")),
                "limits": _int(kv.get("gt_limits")),
                "rc6_ticks": _int(kv.get("rc6_ticks")),
                "mc6_ticks": _int(kv.get("mc6_ticks")),
                "rc6_tick_ns": _int(kv.get("rc6_tick_ns"), 1280),
            }
        elif first == "intel_display":
            sample["intel_display"] = {k: _int(v) for k, v in kv.items()}
        elif first == "display_backlight" or "display_backlight" in tokens:
            if "power_profile" in kv:
                sample["power_profile"] = kv.get("power_profile")
            sample["display_backlight"] = {
                "available": _int(kv.get("available"), 0) != 0,
                "nits": _int(kv.get("nits")),
            }
        elif first == "acpi_power":
            ac_raw = _int(kv.get("ac_online"))
            bat_flags = _opt_nonneg(kv.get("bat_flags"))
            tz_dk = _opt_nonneg(kv.get("tz_dk"))
            sample["acpi_power"] = {
                "observed_ns": _int(kv.get("observed_ns")),
                "ac_online": None if (ac_raw is None or ac_raw < 0) else (ac_raw != 0),
                "bat_flags": bat_flags,
                "bat_state": battery_state_label(bat_flags),
                "bat_unit": _opt_nonneg(kv.get("bat_unit")),
                "bat_rate": _opt_nonneg(kv.get("bat_rate")),
                "bat_rem": _opt_nonneg(kv.get("bat_rem")),
                "bat_full": _opt_nonneg(kv.get("bat_full")),
                "bat_design": _opt_nonneg(kv.get("bat_design")),
                "bat_mv": _opt_nonneg(kv.get("bat_mv")),
                "bat_design_mv": _opt_nonneg(kv.get("bat_design_mv")),
                "bat_pct": _opt_nonneg(kv.get("bat_pct")),
                "bat_cycles": _opt_nonneg(kv.get("bat_cycles")),
                "bat_rate_mw": _opt_nonneg(kv.get("bat_rate_mw")),
                "bat_rem_mwh": _opt_nonneg(kv.get("bat_rem_mwh")),
                "bat_full_mwh": _opt_nonneg(kv.get("bat_full_mwh")),
                "bat_design_mwh": _opt_nonneg(kv.get("bat_design_mwh")),
                "tz_dk": tz_dk,
                "tz_c": round((tz_dk - 2732) / 10.0, 1) if tz_dk is not None and tz_dk >= 2000 else None,
                "ec_attached": _int(kv.get("ec_attached"), 0),
                "ec_reads": _int(kv.get("ec_reads"), 0),
                "ec_errors": _int(kv.get("ec_errors"), 0),
            }
        elif first == "subsystems":
            sample["subsystems"] = {
                "nvme_read_bytes": _int(kv.get("nvme_read_bytes"), 0),
                "nvme_written_bytes": _int(kv.get("nvme_written_bytes"), 0),
                "ext4_read_bytes": _int(kv.get("ext4_read_bytes"), 0),
                "ext4_written_bytes": _int(kv.get("ext4_written_bytes"), 0),
                "wifi_irq": _int(kv.get("wifi_irq"), 0),
            }

    if rapl:
        sample["rapl"] = rapl
    sample["cpus"] = cpus
    return sample


def delta_wrapped(curr: int | None, prev: int | None, bits: int = 32) -> int | None:
    if curr is None or prev is None:
        return None
    mask = (1 << bits) - 1
    return (curr - prev) & mask


def delta_u64(curr: int | None, prev: int | None) -> int | None:
    if curr is None or prev is None or curr < prev:
        return None
    return curr - prev


def compute_interval(prev: dict[str, Any], curr: dict[str, Any]) -> dict[str, Any]:
    """Compute Watts, C-state residencies, GPU RC6, and wakeup rates over [prev, curr]."""
    dt_s: float | None = None
    if curr.get("monotonic_ms") is not None and prev.get("monotonic_ms") is not None:
        dm = curr["monotonic_ms"] - prev["monotonic_ms"]
        if dm > 0:
            dt_s = dm / 1000.0
    if dt_s is None:
        dh = curr["host_ts"] - prev["host_ts"]
        if dh > 0:
            dt_s = dh

    out: dict[str, Any] = {
        "monotonic_ms": curr.get("monotonic_ms"),
        "dt_s": round(dt_s, 4) if dt_s is not None else None,
    }

    # --- RAPL Power & Package C-states ---
    pr, cr = prev.get("rapl"), curr.get("rapl")
    if pr and cr and dt_s and dt_s > 0:
        exp = cr.get("energy_unit_exponent")
        bits = cr.get("counter_bits") or 32
        if exp is not None and 0 <= exp <= 31:
            unit_j = 1.0 / float(1 << exp)
            for field, key in (
                ("pkg_energy_ticks", "pkg_w"),
                ("pp0_energy_ticks", "pp0_w"),
                ("pp1_energy_ticks", "pp1_w"),
                ("psys_energy_ticks", "psys_w"),
            ):
                d = delta_wrapped(cr.get(field), pr.get(field), bits)
                if d is not None:
                    out[key] = round((d * unit_j) / dt_s, 3)
            if "pkg_w" in out and "pp0_w" in out and "pp1_w" in out:
                out["uncore_w"] = round(max(0.0, out["pkg_w"] - out["pp0_w"] - out["pp1_w"]), 3)

        dtsc = delta_u64(cr.get("pkg_tsc"), pr.get("pkg_tsc"))
        if dtsc and dtsc > 0:
            res_sum = 0.0
            any_c = False
            for field, key in (
                ("pkg_c2", "pc2_pct"),
                ("pkg_c6", "pc6_pct"),
                ("pkg_c8", "pc8_pct"),
                ("pkg_c10", "pc10_pct"),
            ):
                dc = delta_u64(cr.get(field), pr.get(field))
                if dc is not None:
                    pct = min(100.0, max(0.0, (dc / dtsc) * 100.0))
                    out[key] = round(pct, 2)
                    res_sum += pct
                    any_c = True
            if any_c:
                out["pkg_active_pct"] = round(max(0.0, 100.0 - res_sum), 2)
            for field, key in (("core_c6", "cc6_pct"), ("core_c7", "cc7_pct")):
                dc = delta_u64(cr.get(field), pr.get(field))
                if dc is not None:
                    out[key] = round(min(100.0, max(0.0, (dc / dtsc) * 100.0)), 2)
        if cr.get("pkg_temp_c") is not None:
            out["pkg_temp_c"] = cr["pkg_temp_c"]
        if cr.get("perf_limit") is not None:
            out["perf_limit"] = cr["perf_limit"]
        if cr.get("hwp_profile") is not None:
            out["hwp_profile"] = cr["hwp_profile"]

    # --- Intel GT Frequency & RC6 ---
    pg, cg = prev.get("gt"), curr.get("gt")
    if cg:
        out["gt_actual_mhz"] = cg.get("actual_mhz")
        out["gt_requested_mhz"] = cg.get("requested_mhz")
        out["gt_limits"] = cg.get("limits")
        if pg:
            dns = delta_u64(cg.get("sample_ns"), pg.get("sample_ns"))
            drc6 = delta_wrapped(cg.get("rc6_ticks"), pg.get("rc6_ticks"), 32)
            tick_ns = cg.get("rc6_tick_ns") or 1280
            if dns and dns > 0 and drc6 is not None:
                out["gt_rc6_pct"] = round(min(100.0, max(0.0, (drc6 * tick_ns / dns) * 100.0)), 2)
            dmc6 = delta_wrapped(cg.get("mc6_ticks"), pg.get("mc6_ticks"), 32)
            if dns and dns > 0 and dmc6 is not None:
                out["gt_mc6_pct"] = round(min(100.0, max(0.0, (dmc6 * tick_ns / dns) * 100.0)), 2)

    # --- Display Backlight ---
    bl = curr.get("display_backlight")
    if bl and bl.get("available"):
        out["backlight_nits"] = bl.get("nits")

    # --- ACPI Battery / AC / Thermal Zone ---
    acpi = curr.get("acpi_power")
    if acpi:
        out["ac_online"] = acpi.get("ac_online")
        out["bat_state"] = acpi.get("bat_state")
        out["bat_pct"] = acpi.get("bat_pct")
        out["bat_mv"] = acpi.get("bat_mv")
        out["tz_c"] = acpi.get("tz_c")
        out["ec_attached"] = acpi.get("ec_attached")
        out["ec_errors"] = acpi.get("ec_errors")
        rate_mw = acpi.get("bat_rate_mw")
        rem_mwh = acpi.get("bat_rem_mwh")
        full_mwh = acpi.get("bat_full_mwh")
        if rate_mw is not None:
            out["bat_w"] = round(rate_mw / 1000.0, 3)
        if rem_mwh is not None:
            out["bat_rem_wh"] = round(rem_mwh / 1000.0, 3)
        if full_mwh is not None:
            out["bat_full_wh"] = round(full_mwh / 1000.0, 3)
        if acpi.get("bat_state") == "discharging" and rate_mw and rem_mwh:
            out["est_hours"] = round(rem_mwh / rate_mw, 2)

    # --- Per-CPU Wakeups & Effective Frequency ---
    pcpus, ccpus = prev.get("cpus") or {}, curr.get("cpus") or {}
    if dt_s and dt_s > 0 and ccpus:
        tot_timer = 0
        tot_ipi = 0
        tot_idle = 0
        per_cpu_wakes: list[tuple[float, str]] = []
        eff_mhz_list: list[float] = []
        c0_list: list[float] = []
        tsc_hz = curr.get("tsc_hz") or 0

        for cid, cinfo in ccpus.items():
            pinfo = pcpus.get(cid)
            if not pinfo:
                continue
            dt_irqs = delta_u64(cinfo.get("timer_irqs"), pinfo.get("timer_irqs")) or 0
            di_irqs = delta_u64(cinfo.get("ipi_irqs"), pinfo.get("ipi_irqs")) or 0
            didle = delta_u64(cinfo.get("idle_entries"), pinfo.get("idle_entries")) or 0
            tot_timer += dt_irqs
            tot_ipi += di_irqs
            tot_idle += didle
            per_cpu_wakes.append(((dt_irqs + di_irqs) / dt_s, cid))

            if (cinfo.get("generation") is not None and pinfo.get("generation") is not None
                    and cinfo["generation"] > pinfo["generation"]):
                da = delta_u64(cinfo.get("aperf"), pinfo.get("aperf"))
                dm = delta_u64(cinfo.get("mperf"), pinfo.get("mperf"))
                dt = delta_u64(cinfo.get("tsc"), pinfo.get("tsc"))
                if da is not None and dm and dm > 0 and tsc_hz > 0:
                    eff_mhz_list.append((tsc_hz / 1_000_000.0) * (da / dm))
                if dm is not None and dt and dt > 0:
                    c0_list.append(min(100.0, max(0.0, (dm / dt) * 100.0)))

        out["timer_irqs_s"] = round(tot_timer / dt_s, 1)
        out["ipi_irqs_s"] = round(tot_ipi / dt_s, 1)
        out["idle_entries_s"] = round(tot_idle / dt_s, 1)
        per_cpu_wakes.sort(reverse=True)
        out["top_wake_cpus"] = [
            {"cpu": int(cid), "irqs_s": round(rate, 1)}
            for rate, cid in per_cpu_wakes[:3]
            if rate > 0
        ]
        if eff_mhz_list:
            out["cpu_avg_mhz"] = round(sum(eff_mhz_list) / len(eff_mhz_list), 1)
            out["cpu_max_mhz"] = round(max(eff_mhz_list), 1)
        if c0_list:
            out["cpu_c0_pct"] = round(sum(c0_list) / len(c0_list), 2)

    # --- Subsystems ---
    psub, csub = prev.get("subsystems"), curr.get("subsystems")
    if psub and csub and dt_s and dt_s > 0:
        dwifi = delta_u64(csub.get("wifi_irq"), psub.get("wifi_irq"))
        if dwifi is not None:
            out["wifi_irqs_s"] = round(dwifi / dt_s, 1)
        for field, key in (
            ("nvme_read_bytes", "nvme_read_kib_s"),
            ("nvme_written_bytes", "nvme_write_kib_s"),
            ("ext4_read_bytes", "ext4_read_kib_s"),
            ("ext4_written_bytes", "ext4_write_kib_s"),
        ):
            db = delta_u64(csub.get(field), psub.get(field))
            if db is not None:
                out[key] = round((db / 1024.0) / dt_s, 1)

    return out


NUMERIC_METRICS = (
    "bat_w", "pkg_w", "pp0_w", "pp1_w", "psys_w", "uncore_w",
    "pc2_pct", "pc6_pct", "pc8_pct", "pc10_pct", "pkg_active_pct",
    "gt_actual_mhz", "gt_rc6_pct",
    "cpu_avg_mhz", "cpu_max_mhz", "cpu_c0_pct",
    "timer_irqs_s", "ipi_irqs_s", "idle_entries_s", "wifi_irqs_s",
    "pkg_temp_c", "tz_c", "backlight_nits",
)


def summarize_capture(samples: list[dict[str, Any]], intervals: list[dict[str, Any]]) -> dict[str, Any]:
    """Aggregate mean/min/max/p95 stats and battery Wh drain over a capture."""
    summary: dict[str, Any] = {
        "sample_count": len(samples),
        "interval_count": len(intervals),
        "duration_s": round(sum(iv.get("dt_s") or 0.0 for iv in intervals), 2),
        "metrics": {},
    }
    for key in NUMERIC_METRICS:
        vals = [float(iv[key]) for iv in intervals if iv.get(key) is not None]
        if not vals:
            continue
        vals_sorted = sorted(vals)
        p95_idx = min(len(vals_sorted) - 1, math.ceil(len(vals_sorted) * 0.95) - 1)
        summary["metrics"][key] = {
            "mean": round(statistics.fmean(vals), 3),
            "min": round(vals_sorted[0], 3),
            "p50": round(statistics.median(vals_sorted), 3),
            "p95": round(vals_sorted[p95_idx], 3),
            "max": round(vals_sorted[-1], 3),
        }

    # Battery energy delta over the full capture window
    if len(samples) >= 2:
        first_acpi = samples[0].get("acpi_power") or {}
        last_acpi = samples[-1].get("acpi_power") or {}
        rem0 = first_acpi.get("bat_rem_mwh")
        rem1 = last_acpi.get("bat_rem_mwh")
        dur_s = summary["duration_s"]
        bat_summary: dict[str, Any] = {
            "ac_online": last_acpi.get("ac_online"),
            "bat_state": last_acpi.get("bat_state"),
            "start_pct": first_acpi.get("bat_pct"),
            "end_pct": last_acpi.get("bat_pct"),
            "full_wh": round(last_acpi["bat_full_mwh"] / 1000.0, 3) if last_acpi.get("bat_full_mwh") else None,
            "ec_attached": last_acpi.get("ec_attached"),
            "ec_errors": last_acpi.get("ec_errors"),
        }
        if rem0 is not None and rem1 is not None and dur_s > 0:
            drain_mwh = rem0 - rem1
            bat_summary["drain_mwh"] = drain_mwh
            bat_summary["avg_drain_w"] = round((drain_mwh * 3600.0) / (dur_s * 1000.0), 3)
        summary["battery"] = bat_summary

    return summary


def format_interval_line(index: int, iv: dict[str, Any]) -> str:
    def f(key: str, fmt: str = "{:.2f}", unit: str = "") -> str:
        v = iv.get(key)
        return "-" if v is None else f"{fmt.format(v)}{unit}"

    parts = [
        f"#{index:03d}",
        f"dt={f('dt_s', '{:.2f}', 's')}",
        f"BAT={f('bat_w', '{:.2f}', 'W')}({iv.get('bat_pct', '-')}%)",
        f"PKG={f('pkg_w', '{:.2f}', 'W')}",
        f"PP0={f('pp0_w', '{:.2f}', 'W')}",
        f"PP1={f('pp1_w', '{:.2f}', 'W')}",
        f"PSYS={f('psys_w', '{:.2f}', 'W')}",
        f"PC6={f('pc6_pct', '{:.1f}', '%')}",
        f"PC8={f('pc8_pct', '{:.1f}', '%')}",
        f"PC10={f('pc10_pct', '{:.1f}', '%')}",
        f"RC6={f('gt_rc6_pct', '{:.1f}', '%')}",
        f"GT={f('gt_actual_mhz', '{:.0f}', 'MHz')}",
        f"TMR={f('timer_irqs_s', '{:.0f}', '/s')}",
        f"IPI={f('ipi_irqs_s', '{:.0f}', '/s')}",
        f"WIFI={f('wifi_irqs_s', '{:.0f}', '/s')}",
        f"T={f('pkg_temp_c', '{:.0f}', 'C')}",
    ]
    return " ".join(parts)


def format_summary_table(summary: dict[str, Any], title: str = "Power Telemetry Summary") -> str:
    lines = [
        f"=== {title} ({summary['sample_count']} samples, {summary['duration_s']}s) ===",
        f"{'Metric':<18} {'Mean':>9} {'P50':>9} {'P95':>9} {'Min':>9} {'Max':>9}",
        "-" * 68,
    ]
    for key, stats in summary.get("metrics", {}).items():
        lines.append(
            f"{key:<18} {stats['mean']:>9.3f} {stats['p50']:>9.3f} {stats['p95']:>9.3f} "
            f"{stats['min']:>9.3f} {stats['max']:>9.3f}"
        )
    bat = summary.get("battery")
    if bat:
        lines.append("-" * 68)
        lines.append(
            f"Battery: state={bat.get('bat_state')} ac={bat.get('ac_online')} "
            f"pct={bat.get('start_pct')}->{bat.get('end_pct')}% full={bat.get('full_wh')}Wh "
            f"drain={bat.get('drain_mwh', '-')}mWh avg_drain={bat.get('avg_drain_w', '-')}W "
            f"ec={bat.get('ec_attached')} ec_err={bat.get('ec_errors')}"
        )
    return "\n".join(lines)


def format_comparison(summary_a: dict[str, Any], summary_b: dict[str, Any], label_a: str, label_b: str) -> str:
    lines = [
        f"| Metric | {label_a} (mean) | {label_b} (mean) | Delta |",
        "| --- | ---: | ---: | ---: |",
    ]
    all_keys = [k for k in NUMERIC_METRICS if k in summary_a["metrics"] or k in summary_b["metrics"]]
    for key in all_keys:
        va = summary_a["metrics"].get(key, {}).get("mean")
        vb = summary_b["metrics"].get(key, {}).get("mean")
        sa = "-" if va is None else f"{va:.3f}"
        sb = "-" if vb is None else f"{vb:.3f}"
        sd = "-" if (va is None or vb is None) else f"{vb - va:+.3f}"
        lines.append(f"| `{key}` | {sa} | {sb} | {sd} |")
    return "\n".join(lines)


def load_jsonl(path: Path) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    samples: list[dict[str, Any]] = []
    intervals: list[dict[str, Any]] = []
    for raw in path.read_text().splitlines():
        if not raw.strip():
            continue
        rec = json.loads(raw)
        if "sample" in rec:
            samples.append(rec["sample"])
            if rec.get("interval"):
                intervals.append(rec["interval"])
        else:
            samples.append(rec)
    if not intervals and len(samples) >= 2:
        for i in range(1, len(samples)):
            intervals.append(compute_interval(samples[i - 1], samples[i]))
    return samples, intervals


def run_capture(args: argparse.Namespace) -> int:
    key = args.key.read_bytes()
    if len(key) != 32:
        raise SystemExit("expected a 32-byte control key")
    endpoints = [item.rsplit(":", 1) for item in [args.peer, *args.alternate]]
    peers = MonitorPeers([(host, int(port)) for host, port in endpoints], key, timeout=args.timeout)

    out_dir: Path = args.out_dir
    out_dir.mkdir(parents=True, exist_ok=True)
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    safe_label = "".join(c if c.isalnum() or c in "-_" else "_" for c in args.label)
    jsonl_path = out_dir / f"{stamp}-{safe_label}.jsonl"
    summary_path = out_dir / f"{stamp}-{safe_label}.summary.json"

    samples: list[dict[str, Any]] = []
    intervals: list[dict[str, Any]] = []
    start = time.monotonic()
    deadline = start + args.duration if args.duration is not None else None

    with jsonl_path.open("w") as sink:
        idx = 0
        while True:
            t0 = time.monotonic()
            payload = peers.query("power").decode("utf-8", errors="replace")
            sample = parse_power_payload(payload, host_ts=time.time())
            iv = compute_interval(samples[-1], sample) if samples else None
            samples.append(sample)
            if iv is not None:
                intervals.append(iv)
                print(format_interval_line(idx, iv), flush=True)
            else:
                acpi = sample.get("acpi_power") or {}
                print(
                    f"#000 baseline ac={acpi.get('ac_online')} bat={acpi.get('bat_state')} "
                    f"pct={acpi.get('bat_pct')}% ec={acpi.get('ec_attached')} "
                    f"rapl={'ok' if sample.get('rapl') else 'unavailable'}",
                    flush=True,
                )
            sink.write(json.dumps({"sample": sample, "interval": iv}) + "\n")
            sink.flush()
            idx += 1

            if args.samples is not None and idx >= args.samples:
                break
            if deadline is not None and time.monotonic() >= deadline:
                break
            sleep_for = args.interval - (time.monotonic() - t0)
            if sleep_for > 0:
                time.sleep(sleep_for)

    summary = summarize_capture(samples, intervals)
    summary["label"] = args.label
    summary["jsonl_path"] = str(jsonl_path)
    summary_path.write_text(json.dumps(summary, indent=2) + "\n")
    print()
    print(format_summary_table(summary, title=f"Capture: {args.label}"))
    print(f"\nSaved JSONL:   {jsonl_path}")
    print(f"Saved Summary: {summary_path}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)

    cap = sub.add_parser("capture", help="Poll live guest `power` telemetry and save JSONL + summary")
    cap.add_argument("--peer", required=True, help="guest IPv4:port (e.g. 192.168.8.170:48163)")
    cap.add_argument("--alternate", action="append", default=[], metavar="HOST:PORT")
    cap.add_argument("--key", type=Path, required=True, help="32-byte journal/control key file")
    cap.add_argument("--interval", type=float, default=1.0, help="seconds between samples (default: 1.0)")
    cap.add_argument("--duration", type=float, default=30.0, help="capture duration in seconds (default: 30)")
    cap.add_argument("--samples", type=int, default=None, help="stop after N samples")
    cap.add_argument("--timeout", type=float, default=5.0, help="RPC timeout per query in seconds")
    cap.add_argument("--label", default="session", help="short tag for output files")
    cap.add_argument("--out-dir", type=Path, default=Path("target/power-telemetry"))

    summ = sub.add_parser("summary", help="Print aggregate summary for a saved JSONL capture")
    summ.add_argument("jsonl", type=Path)

    cmp_p = sub.add_parser("compare", help="Compare two saved JSONL captures side by side")
    cmp_p.add_argument("before", type=Path)
    cmp_p.add_argument("after", type=Path)

    args = parser.parse_args(argv)
    if args.mode == "capture":
        return run_capture(args)
    if args.mode == "summary":
        samples, intervals = load_jsonl(args.jsonl)
        print(format_summary_table(summarize_capture(samples, intervals), title=args.jsonl.name))
        return 0
    if args.mode == "compare":
        sa, ia = load_jsonl(args.before)
        sb, ib = load_jsonl(args.after)
        print(format_comparison(
            summarize_capture(sa, ia),
            summarize_capture(sb, ib),
            args.before.stem,
            args.after.stem,
        ))
        return 0
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
