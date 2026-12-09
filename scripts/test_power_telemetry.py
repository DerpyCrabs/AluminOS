#!/usr/bin/env python3
"""Unit tests for scripts/power_telemetry.py."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import power_telemetry as pt  # noqa: E402


SAMPLE_THINKPAD_0 = """\
monotonic_ms=10000 package_energy_ticks=4294950912 energy_unit_exponent=14 counter_bits=32
rapl_domains pp0_energy_ticks=100000 pp1_energy_ticks=50000 psys_energy_ticks=500000 pkg_c2=1000000000 pkg_c6=2000000000 pkg_c8=3000000000 pkg_c10=4000000000 pkg_tsc=10000000000 pkg_temp_c=42 perf_limit=0x0 hwp_profile=B
cpu=0 hwp_min=4 hwp_max=48 hwp_desired=0 hwp_epp=128
cpu=1 hwp_min=4 hwp_max=48 hwp_desired=0 hwp_epp=128
cpu_sample_request=10 tsc_hz=2000000000
cpu=0 generation=9 tsc=10000000000 aperf=2000000000 mperf=2000000000
cpu=1 generation=9 tsc=10000000000 aperf=1000000000 mperf=1000000000
cpu_idle cpu=0 timer_irqs=1000 ipi_irqs=200 idle_entries=1100 idle_ipis=150
cpu_idle cpu=1 timer_irqs=500 ipi_irqs=100 idle_entries=600 idle_ipis=80
gt_sample_ns=10000000000 gt_actual_mhz=300 gt_requested_mhz=300 gt_limits=0x0 rc6_ticks=1000000 rc6_tick_ns=1280
power_profile=balanced display_backlight available=1 nits=5
acpi_power observed_ns=9900000000 ac_online=0 bat_flags=1 bat_unit=0 bat_rate=6500 bat_rem=45500 bat_full=57000 bat_design=57000 bat_mv=15400 bat_design_mv=15440 bat_pct=80 bat_cycles=5 bat_rate_mw=6500 bat_rem_mwh=45500 bat_full_mwh=57000 bat_design_mwh=57000 tz_dk=3152 ec_attached=1 ec_reads=40 ec_errors=0
subsystems nvme_read_bytes=1048576 nvme_written_bytes=4096 ext4_read_bytes=2097152 ext4_written_bytes=8192 wifi_irq=200
"""

# 2.0 seconds later:
# - pkg_energy wraps across 2^32: 4294950912 (-16384) -> 163840 => delta = 180224 ticks
#   With exp=14 (16384 ticks/J): 180224 / 16384 = 11.0 J / 2.0 s = 5.5 W!
# - pp0 delta = 65536 ticks = 4.0 J / 2 s = 2.0 W
# - pp1 delta = 32768 ticks = 2.0 J / 2 s = 1.0 W
# - uncore = 5.5 - 2.0 - 1.0 = 2.5 W
# - psys delta = 229376 ticks = 14.0 J / 2 s = 7.0 W
# - pkg_tsc delta = 4_000_000_000; pc2=+400M (10%), pc6=+800M (20%), pc8=+800M (20%), pc10=+1600M (40%) => active=10%
# - gt_sample_ns delta = 2_000_000_000 ns; rc6_ticks delta = 1_250_000 * 1280 ns = 1_600_000_000 ns => 80.0%
SAMPLE_THINKPAD_1 = """\
monotonic_ms=12000 package_energy_ticks=163840 energy_unit_exponent=14 counter_bits=32
rapl_domains pp0_energy_ticks=165536 pp1_energy_ticks=82768 psys_energy_ticks=729376 pkg_c2=1400000000 pkg_c6=2800000000 pkg_c8=3800000000 pkg_c10=5600000000 pkg_tsc=14000000000 pkg_temp_c=43 perf_limit=0x0 hwp_profile=B
cpu=0 hwp_min=4 hwp_max=48 hwp_desired=0 hwp_epp=128
cpu=1 hwp_min=4 hwp_max=48 hwp_desired=0 hwp_epp=128
cpu_sample_request=11 tsc_hz=2000000000
cpu=0 generation=10 tsc=14000000000 aperf=2600000000 mperf=2400000000
cpu=1 generation=10 tsc=14000000000 aperf=1200000000 mperf=1200000000
cpu_idle cpu=0 timer_irqs=1120 ipi_irqs=240 idle_entries=1260 idle_ipis=170
cpu_idle cpu=1 timer_irqs=540 ipi_irqs=120 idle_entries=650 idle_ipis=90
gt_sample_ns=12000000000 gt_actual_mhz=300 gt_requested_mhz=300 gt_limits=0x0 rc6_ticks=2250000 rc6_tick_ns=1280
display_backlight available=1 nits=5
acpi_power observed_ns=11900000000 ac_online=0 bat_flags=1 bat_unit=0 bat_rate=6400 bat_rem=45496 bat_full=57000 bat_design=57000 bat_mv=15390 bat_design_mv=15440 bat_pct=80 bat_cycles=5 bat_rate_mw=6400 bat_rem_mwh=45496 bat_full_mwh=57000 bat_design_mwh=57000 tz_dk=3162 ec_attached=1 ec_reads=46 ec_errors=0
subsystems nvme_read_bytes=1056768 nvme_written_bytes=4096 ext4_read_bytes=2105344 ext4_written_bytes=8192 wifi_irq=220
"""

SAMPLE_QEMU = """\
monotonic_ms=5000 package_energy=unavailable
cpu_sample_request=1 tsc_hz=0
cpu_idle cpu=0 timer_irqs=10 ipi_irqs=0 idle_entries=12 idle_ipis=0
display_backlight available=0 nits=5
acpi_power observed_ns=100000000 ac_online=-1 bat_flags=-1 bat_unit=-1 bat_rate=-1 bat_rem=-1 bat_full=-1 bat_design=-1 bat_mv=-1 bat_design_mv=-1 bat_pct=-1 bat_cycles=-1 bat_rate_mw=-1 bat_rem_mwh=-1 bat_full_mwh=-1 bat_design_mwh=-1 tz_dk=-1 ec_attached=0 ec_reads=0 ec_errors=0
subsystems nvme_read_bytes=0 nvme_written_bytes=0 ext4_read_bytes=0 ext4_written_bytes=0 wifi_irq=0
"""


class PowerTelemetryTests(unittest.TestCase):
    def test_parse_and_interval_with_rapl_wraparound_and_battery(self) -> None:
        s0 = pt.parse_power_payload(SAMPLE_THINKPAD_0, host_ts=100.0)
        s1 = pt.parse_power_payload(SAMPLE_THINKPAD_1, host_ts=102.0)

        self.assertEqual(s0["power_profile"], "balanced")
        self.assertEqual(s0["display_backlight"], {"available": True, "nits": 5})
        self.assertEqual(s0["acpi_power"]["bat_state"], "discharging")
        self.assertAlmostEqual(s0["acpi_power"]["tz_c"], 42.0)

        iv = pt.compute_interval(s0, s1)
        self.assertAlmostEqual(iv["dt_s"], 2.0)
        self.assertAlmostEqual(iv["pkg_w"], 5.5, places=3)
        self.assertAlmostEqual(iv["pp0_w"], 2.0, places=3)
        self.assertAlmostEqual(iv["pp1_w"], 1.0, places=3)
        self.assertAlmostEqual(iv["uncore_w"], 2.5, places=3)
        self.assertAlmostEqual(iv["psys_w"], 7.0, places=3)

        self.assertAlmostEqual(iv["pc2_pct"], 10.0, places=2)
        self.assertAlmostEqual(iv["pc6_pct"], 20.0, places=2)
        self.assertAlmostEqual(iv["pc8_pct"], 20.0, places=2)
        self.assertAlmostEqual(iv["pc10_pct"], 40.0, places=2)
        self.assertAlmostEqual(iv["pkg_active_pct"], 10.0, places=2)

        self.assertAlmostEqual(iv["gt_rc6_pct"], 80.0, places=2)
        self.assertEqual(iv["backlight_nits"], 5)
        self.assertAlmostEqual(iv["bat_w"], 6.4, places=3)
        self.assertAlmostEqual(iv["est_hours"], round(45496 / 6400, 2), places=2)

        # CPU0: (120 timer + 40 ipi)/2s = 80/s; CPU1: (40 timer + 20 ipi)/2s = 30/s
        self.assertAlmostEqual(iv["timer_irqs_s"], 80.0)
        self.assertAlmostEqual(iv["ipi_irqs_s"], 30.0)
        self.assertEqual(iv["top_wake_cpus"][0], {"cpu": 0, "irqs_s": 80.0})
        # CPU0 aperf/mperf = 600M/400M * 2000 MHz = 3000 MHz; CPU1 = 200M/200M * 2000 = 2000 MHz
        self.assertAlmostEqual(iv["cpu_avg_mhz"], 2500.0)
        self.assertAlmostEqual(iv["cpu_max_mhz"], 3000.0)
        # Wi-Fi IRQs: 20 / 2s = 10/s; NVMe read: 8192 B / 1024 / 2s = 4.0 KiB/s
        self.assertAlmostEqual(iv["wifi_irqs_s"], 10.0)
        self.assertAlmostEqual(iv["nvme_read_kib_s"], 4.0)

    def test_qemu_absent_sensors_stay_none(self) -> None:
        s0 = pt.parse_power_payload(SAMPLE_QEMU, host_ts=1.0)
        s1 = pt.parse_power_payload(SAMPLE_QEMU.replace("monotonic_ms=5000", "monotonic_ms=6000"), host_ts=2.0)
        self.assertIsNone(s0["rapl"])
        self.assertEqual(s0["acpi_power"]["bat_state"], "absent")
        self.assertIsNone(s0["acpi_power"]["ac_online"])
        self.assertIsNone(s0["acpi_power"]["bat_rate_mw"])
        iv = pt.compute_interval(s0, s1)
        self.assertNotIn("pkg_w", iv)
        self.assertNotIn("bat_w", iv)
        self.assertNotIn("backlight_nits", iv)

    def test_summary_and_compare_jsonl(self) -> None:
        s0 = pt.parse_power_payload(SAMPLE_THINKPAD_0, host_ts=100.0)
        s1 = pt.parse_power_payload(SAMPLE_THINKPAD_1, host_ts=102.0)
        iv = pt.compute_interval(s0, s1)
        with tempfile.TemporaryDirectory() as tmp:
            p1 = Path(tmp) / "before.jsonl"
            p2 = Path(tmp) / "after.jsonl"
            p1.write_text(
                json.dumps({"sample": s0, "interval": None}) + "\n"
                + json.dumps({"sample": s1, "interval": iv}) + "\n"
            )
            iv_better = dict(iv, pkg_w=3.0, bat_w=4.2, pc10_pct=75.0)
            p2.write_text(
                json.dumps({"sample": s0, "interval": None}) + "\n"
                + json.dumps({"sample": s1, "interval": iv_better}) + "\n"
            )
            sa, ia = pt.load_jsonl(p1)
            sb, ib = pt.load_jsonl(p2)
            sum_a = pt.summarize_capture(sa, ia)
            sum_b = pt.summarize_capture(sb, ib)
            self.assertEqual(sum_a["battery"]["drain_mwh"], 4)
            table = pt.format_comparison(sum_a, sum_b, "before", "after")
            self.assertIn("`pkg_w` | 5.500 | 3.000 | -2.500", table)
            self.assertIn("`bat_w` | 6.400 | 4.200 | -2.200", table)
            self.assertIn("`pc10_pct` | 40.000 | 75.000 | +35.000", table)


if __name__ == "__main__":
    unittest.main()
