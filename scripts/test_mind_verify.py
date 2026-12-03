import argparse
import struct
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


if __name__ == "__main__":
    unittest.main()
