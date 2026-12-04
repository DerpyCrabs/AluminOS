#!/usr/bin/env python3
"""Unit tests for scripts/vm_stress.py command construction, seed handling, and reporting."""
import json
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import vm_stress


class VmStressTests(unittest.TestCase):
    def test_select_cases_by_suite_and_explicit_ids(self):
        smp = vm_stress.select_cases("smp", None)
        self.assertTrue(any(c.id == "smp-scheduler" for c in smp))
        self.assertTrue(all(c.suite == "smp" for c in smp))

        explicit = vm_stress.select_cases("all", "smp-scheduler,ext4-replay,browser-seeded")
        self.assertEqual([c.id for c in explicit], ["smp-scheduler", "ext4-replay", "browser-seeded"])

        with self.assertRaises(ValueError):
            vm_stress.select_cases("all", "nonexistent-case")

    def test_parse_seeds_default_and_explicit(self):
        self.assertEqual(len(vm_stress.parse_seeds(None, 3)), 3)
        self.assertEqual(vm_stress.parse_seeds("11,0x2a,99", 2), [11, 42, 99])

    def test_build_command_seeded_and_diagnostic(self):
        seeded = vm_stress.CASE_MAP["browser-seeded"]
        cmd, env = vm_stress.build_command(seeded, "spark-3", "aarch64", 240, 1337, 29405)
        self.assertEqual(env, {})
        self.assertIn("--machine", cmd)
        self.assertIn("spark-3", cmd)
        self.assertIn("--journal-peer", cmd)
        self.assertIn("127.0.0.1:29405", cmd)
        self.assertIn("--stress-seed", cmd)
        self.assertIn("1337", cmd)

        ext4_diag = vm_stress.CASE_MAP["ext4-read-diagnostic"]
        cmd2, env2 = vm_stress.build_command(ext4_diag, "spark-3", "aarch64", 180, None, 29406)
        self.assertEqual(env2, {"ALUMINOS_EXT4_READ_DIAGNOSTIC": "1"})
        self.assertNotIn("--stress-seed", cmd2)

    def test_x86_only_boot_cases_skipped_on_spark3(self):
        for case_id in ("boot-reboot", "boot-recovery", "boot-watchdog"):
            self.assertEqual(vm_stress.CASE_MAP[case_id].arches, ("x86_64",))
        with tempfile.TemporaryDirectory() as tmp:
            out = pathlib.Path(tmp) / "stress-out"
            rc = vm_stress.main([
                "--machine", "spark-3",
                "--cases", "boot-reboot,boot-recovery,boot-watchdog",
                "--iterations", "1",
                "--output-dir", str(out),
            ])
            self.assertEqual(rc, 0)
            summary = json.loads((out / "summary.json").read_text())
            self.assertEqual(summary["skipped"], 3)
            self.assertEqual(summary["failed"], 0)
            self.assertEqual(summary["passed"], 0)

    def test_preserve_failure_artifacts_and_render_markdown(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            ev = tmp_path / "evidence"
            run_dir = ev / "logs" / "run-123-456"
            run_dir.mkdir(parents=True)
            (ev / "summary.json").write_text(json.dumps({"exit_code": 1, "remote_directory": "/remote/x"}))
            (run_dir / "failure-state.json").write_text(json.dumps({"error": "guest panic at foo.rs:42"}))
            (run_dir / "serial.log").write_text("AluminOS: kernel panic at foo.rs:42\n")
            (run_dir / "outcome.json").write_text(json.dumps({"success": False, "root_verified": False}))

            self.assertEqual(vm_stress.extract_failure_line(ev), "guest panic at foo.rs:42")
            cap = tmp_path / "capture"
            vm_stress.preserve_failure_artifacts(ev, cap, "stdout text\n")
            self.assertTrue((cap / "summary.json").is_file())
            self.assertTrue((cap / "run-123-456" / "serial.log").is_file())
            self.assertTrue((cap / "run-123-456" / "failure-state.json").is_file())

            md = vm_stress.render_markdown({
                "run_id": "run-test",
                "machine": "spark-3",
                "arch": "aarch64",
                "runner": "spark-3",
                "suite": "smp",
                "iterations": 1,
                "seeds": [1001],
                "passed": 0,
                "failed": 1,
                "skipped": 0,
                "total_wall_seconds": 12.3,
                "results": [{
                    "case": "smp-scheduler",
                    "iteration": 1,
                    "seed": None,
                    "status": "FAIL",
                    "exit_code": 1,
                    "wall_seconds": 12.3,
                    "evidence_dir": str(ev),
                    "failure_capture_dir": str(cap),
                    "failure_line": "guest panic at foo.rs:42",
                    "outcome": {"root_verified": False},
                    "reproducer": "ALUMINOS_DIAGNOSTIC=smp-scheduler scripts/remote.sh run --machine spark-3 --case browser --timeout 120",
                }],
            })
            self.assertIn("smp-scheduler", md)
            self.assertIn("guest panic at foo.rs:42", md)


if __name__ == "__main__":
    unittest.main()
