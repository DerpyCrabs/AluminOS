import argparse
import json
import os
import struct
import subprocess
import tempfile
import time
import unittest
import zlib
from unittest.mock import Mock, patch

from scripts import mind_verify as verify


class MindVerifyTests(unittest.TestCase):
    def test_step_fields(self):
        step = verify.parse_step("name=vm|app=linux-vm|expect=vm PASS")
        self.assertEqual(step.args, [])
        self.assertIsNone(step.fail)
        step = verify.parse_step('name=dx|app=win64|args="two words" -v|timeout=45|'
                                 'expect=PASS|OK|fail=FAIL')
        self.assertEqual(step.args, ["two words", "-v"])
        self.assertEqual(step.timeout, 45)
        self.assertTrue(step.expect.search(b"OK"))
        self.assertTrue(step.fail.search(b"FAIL"))

    def test_bad_steps(self):
        valid = "name=vm|app=linux-vm|expect=PASS"
        for spec in ("bad", "name=vm|app=linux-vm", valid + "|other=x",
                     valid + "|timeout=nan", valid + "|timeout=0", valid + "|args='",
                     valid + "|app=linux-vm", valid + "|fail=[", valid.replace("linux-vm", "unknown")):
            with self.subTest(spec=spec), self.assertRaises(argparse.ArgumentTypeError):
                verify.parse_step(spec)

    def test_deploy_report(self):
        report = b'working\n{"verified": true, "references": 11}\nConnection to mind closed.\n'
        for code in (0, 1, 255):
            self.assertTrue(verify.deploy_verified(code, report))
            self.assertFalse(verify.deploy_verified(code, b'Connection to mind closed.'))
        self.assertFalse(verify.deploy_verified(2, report))
        self.assertFalse(verify.deploy_verified(255, report + b'{"verified":false}'))
        self.assertFalse(verify.deploy_verified(0, b'{"verified":"true"}'))

    def test_fault_ring(self):
        data = bytearray(16384)
        for slot, seq, message in [(0, 5, b"latest"), (2, 3, b"older"), (3, 8, b"torn")]:
            crc = zlib.crc32(seq.to_bytes(8, "little") + message)
            offset = 4096 * slot
            struct.pack_into("<8sQII", data, offset, b"ALUMFLT2", seq, len(message), crc)
            data[offset + 24:offset + 24 + len(message)] = message
        data[-4096 + 24] ^= 1
        self.assertEqual([(r["seq"], r["text"]) for r in verify.decode_faults(data)],
                         [(5, "latest"), (3, "older")])
        with self.assertRaises(ValueError):
            verify.decode_faults(data[:-1])

    def test_only_new_bytes_match(self):
        guest = Mock()
        history = b"FAIL\nPASS\n"
        cursor = len(history)
        guest.journal.side_effect = [(cursor, b"", None), (cursor, b"PA", None), (cursor + 2, b"SS\n", None)]
        guest.query.return_value = b"queued\n"
        step = verify.parse_step("name=test|app=win64|expect=PASS|fail=FAIL")
        verify.run_step(guest, step, time.monotonic() + 2)
        self.assertEqual([call.args[0] for call in guest.journal.call_args_list],
                         [verify.TAIL, cursor, cursor + 2])

    def test_boot_fault_and_incomplete_final_check_fail(self):
        guest = Mock(boot=bytes([1]) * 16)
        guest.query.return_value = b"ready"
        guest.journal.return_value = (0, b"", "terminal")
        with patch.object(verify, "Guest", return_value=guest), patch("builtins.print") as output:
            self.assertEqual(verify.main([]), 1)
            guest.query.side_effect = [b"ready", b"", b"ok", b"queued\n", b"ok", b"queued\n", TimeoutError()]
            guest.journal.side_effect = [(0,b"",None),(0,b"",None),(0,b"A PASS",None),
                                         (6,b"",None),(6,b"B PASS",None)]
            with tempfile.TemporaryDirectory() as directory:
                log = verify.Path(directory)/"journal"
                self.assertEqual(verify.main(["--save-log", str(log), "--step", "name=a|app=win64|expect=PASS",
                                              "--step", "name=b|app=win64|expect=PASS"]), 1)
                self.assertEqual(log.read_bytes(), b"A PASSB PASS")
                report = json.loads(output.call_args.args[0])
                self.assertEqual(report["boot_id"], guest.boot.hex())
                self.assertFalse(report["passed"])
                self.assertEqual([(r["log_offset"], r["log_bytes"]) for r in report["steps"]],
                                 [(0, 6), (6, 6)])

    def test_keepalive_before_each_launch(self):
        guest = Mock(boot=bytes([1]) * 16)
        guest.query.side_effect = [b"ready", b"", TimeoutError(), b"queued\n", b"ok", b"queued\n", b"final"]
        guest.journal.side_effect = [(0, b"", None), (0, b"", None), (0, b"PASS", None),
                                     (4, b"", None), (4, b"PASS", None), (8, b"", None)]
        with patch.object(verify, "Guest", return_value=guest), patch("builtins.print"):
            result = verify.main(["--step", "name=first|app=win64|expect=PASS",
                                  "--step", "name=second|app=win64|expect=PASS"])
        self.assertEqual(result, 0)
        self.assertEqual([call.args[0] for call in guest.query.call_args_list],
                         ["status", "log", "keepalive", "launch", "keepalive", "launch", "status"])

    def test_failed_step_dumps_fault_ring_to_new_file(self):
        with tempfile.TemporaryDirectory() as temp:
            def mind(command, timeout):
                if "debugfs" not in command:
                    return subprocess.CompletedProcess(command, 0, b"", b"")
                shell = """
sudo() {
    [[ $1 == -n ]] || return 1
    shift
    if [[ $1 == debugfs ]]; then
        [[ $2 == -R && $3 == 'dump /kernel-faults '* ]] || return 1
        file=${3#dump /kernel-faults }
        [[ ! -e $file ]] || return 1
        head -c 16384 /dev/zero > "$file"
    else
        "$@"
    fi
}
"""
                return subprocess.run(["bash", "-c", shell + command], capture_output=True,
                                      env={**os.environ, "TMPDIR": temp}, timeout=timeout)

            guest = Mock()
            guest.query.return_value = b"reboot\n"
            report = {"errors": [], "steps": [{"result": "FAIL"}]}
            with patch.object(verify, "mind", side_effect=mind), \
                    patch.object(verify, "decode_faults", wraps=verify.decode_faults) as decode:
                verify.linux_checks(guest, argparse.Namespace(linux_timeout=10), report)
            decode.assert_called_once_with(bytes(16384))
            self.assertEqual(os.listdir(temp), [])

    def test_overwritten_bytes_and_new_failure(self):
        for page, reason in [((101, b"PASS", None), "discontinuity"), ((100, b"FAIL\nPASS", None), "FAIL")]:
            guest = Mock()
            guest.journal.side_effect = [(100, b"", None), page]
            guest.query.return_value = b"queued\n"
            with self.subTest(page=page), self.assertRaisesRegex(RuntimeError, reason):
                verify.run_step(guest, verify.parse_step("name=test|app=win64|expect=PASS|fail=FAIL"),
                                time.monotonic() + 2)

    def test_active_poll_retains_progress_on_terminal_fault(self):
        guest = Mock()
        data = b"AluminOS: win64-dll-attach name=game.dll\nPASS\n"
        guest.journal.side_effect = [(100, b"", None), (100, b"", None), (100, data, "page fault"),
                                     (100 + len(data), b"last line\n", None), RuntimeError("rebooted")]
        guest.query.return_value = b"queued\n"
        step = verify.parse_step("name=game|app=win64|expect=PASS")
        observed = bytearray()
        with patch.object(verify.time, "sleep") as sleep, self.assertRaisesRegex(RuntimeError, "page fault"):
            verify.run_step(guest, step, time.monotonic() + 2, observed)
        sleep.assert_called_once_with(.05)
        self.assertEqual(observed, data + b"last line\n")

    def test_reboot_invalidates_cursor(self):
        guest = verify.Guest(argparse.Namespace(target="localhost:1"))
        guest.boot = bytes([1]) * 16
        payload = bytes(8) + bytes([2]) * 16 + bytes(2) + b"PASS"
        with patch.object(guest, "query", return_value=payload), self.assertRaisesRegex(RuntimeError, "rebooted"):
            guest.journal(0, time.monotonic() + 2)

    def test_deploy_builds_before_installing_and_aborts_on_build_error(self):
        ok_build = subprocess.CompletedProcess([], 0, b"ok\n", b"")
        bad_build = subprocess.CompletedProcess([], 1, b"compile error\n", b"")
        ok_deploy = subprocess.CompletedProcess([], 0, b'{"verified": true}\n', b"")

        # Default --deploy runs build before deploy-physical.
        guest = Mock(boot=bytes([1]) * 16)
        guest.query.side_effect = [b"ready", b"", b"final"]
        guest.journal.return_value = (0, b"", None)
        with patch.object(verify, "Guest", return_value=guest), \
                patch.object(verify.subprocess, "run", side_effect=[ok_build, ok_deploy]) as run, \
                patch("builtins.print"):
            self.assertEqual(verify.main(["--deploy"]), 0)
        self.assertEqual([c.args[0][1] for c in run.call_args_list], ["build", "deploy-physical"])

        # A failing build aborts before deploy-physical.
        with patch.object(verify, "Guest", return_value=guest), \
                patch.object(verify.subprocess, "run", return_value=bad_build) as run, \
                patch("builtins.print"):
            self.assertEqual(verify.main(["--deploy"]), 1)
        self.assertEqual([c.args[0][1] for c in run.call_args_list], ["build"])

        # --no-build skips build explicitly.
        guest.query.side_effect = [b"ready", b"", b"final"]
        with patch.object(verify, "Guest", return_value=guest), \
                patch.object(verify.subprocess, "run", return_value=ok_deploy) as run, \
                patch("builtins.print"):
            self.assertEqual(verify.main(["--deploy", "--no-build"]), 0)
        self.assertEqual([c.args[0][1] for c in run.call_args_list], ["deploy-physical"])

    def test_custom_physical_machine_arguments(self):
        ok_build = subprocess.CompletedProcess([], 0, b"ok\n", b"")
        ok_deploy = subprocess.CompletedProcess([], 0, b'{"verified": true}\n', b"")
        guest = Mock(boot=bytes([1]) * 16)
        guest.query.side_effect = [b"ready", b"", b"final", b"reboot\n"]
        guest.journal.return_value = (0, b"", None)
        ssh_calls = []

        def fake_ssh(host, command, timeout):
            ssh_calls.append((host, command))
            return subprocess.CompletedProcess(command, 0, b"", b"")

        with patch.object(verify, "Guest", return_value=guest), \
                patch.object(verify.subprocess, "run", side_effect=[ok_build, ok_deploy]) as run, \
                patch.object(verify, "run_ssh", side_effect=fake_ssh), \
                patch("builtins.print"):
            rc = verify.main([
                "--machine", "thinkpad",
                "--ssh-host", "tp14",
                "--ext4", "/dev/nvme0n1p5",
                "--bootnext", "0003",
                "--deploy",
                "--reboot-linux",
            ])
        self.assertEqual(rc, 0)
        self.assertEqual(run.call_args_list[0].args[0][1:], ["build", "--machine", "thinkpad"])
        self.assertEqual(
            run.call_args_list[1].args[0][1:],
            ["deploy-physical", "--machine", "thinkpad", "--ext4", "/dev/nvme0n1p5", "--bootnext", "0003", "--reboot"],
        )
        self.assertEqual(ssh_calls[0], ("tp14", "true"))
        self.assertEqual(ssh_calls[1], ("tp14", "sudo -n e2fsck -fn /dev/nvme0n1p5"))


if __name__ == "__main__":
    unittest.main()
