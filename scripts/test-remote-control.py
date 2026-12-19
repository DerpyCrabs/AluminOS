import hmac
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from unittest.mock import patch

from remote_control import BootArchive, MonitorPeers, decode_journal, journal_idle_delay


CLIENT = Path(__file__).with_name("remote_control.py")


class ControlTests(unittest.TestCase):
    def serve(self, listener, body, key, payload):
        challenge = bytes(reversed(range(32)))
        listener.settimeout(4)
        connection, _ = listener.accept()
        with connection, connection.makefile("rb") as stream:
            connection.settimeout(2)
            connection.sendall(challenge)
            self.assertEqual(stream.read(len(body)), body)
            expected = hmac.digest(key, b"AluminOS control request v1" + challenge + body, "sha256")
            self.assertEqual(stream.read(32), expected)
            reply = len(payload).to_bytes(4, "big") + payload
            tag = hmac.digest(key, b"AluminOS control response v1" + challenge + body[:1] + reply, "sha256")
            connection.sendall(reply + tag)
            self.assertEqual(stream.read(1), b"!")

    def test_screenshot_region(self):
        import struct
        import zlib
        with tempfile.TemporaryDirectory() as tmp, socket.socket() as listener:
            key = bytes(range(32))
            keyfile = Path(tmp) / "key"
            keyfile.write_bytes(key)
            image = Path(tmp) / "sample.png"
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            for magic, body, expected_rgb in [
                (b"AS88", bytes([0, 28, 28, 31]), bytes([28, 28, 31])),
                (b"AS56", bytes.fromhex("0000f8"), bytes([255, 0, 0])),
            ]:
                payload = struct.pack(">4s4I", magic, 1, 1, 2880, 1920) + body
                with ThreadPoolExecutor(1) as pool:
                    server = pool.submit(self.serve, listener, struct.pack(">B4H", 27, 1050, 680, 1, 1), key, payload)
                    cli = [sys.executable, "-B", CLIENT, f"127.0.0.1:{listener.getsockname()[1]}",
                           "screenshot", "--key", keyfile, "--out", image, "--region"]
                    result = subprocess.run([*cli, "1050", "680", "1", "1"], capture_output=True, timeout=4)
                    server.result()
                    self.assertEqual(result.returncode, 0, result.stderr)
                png = image.read_bytes()
                self.assertEqual(png[16:24], struct.pack(">2I", 1, 1))
                idat = png.find(b"IDAT")
                length = struct.unpack(">I", png[idat - 4:idat])[0]
                self.assertEqual(zlib.decompress(png[idat + 4:idat + 4 + length]), b"\x00" + expected_rgb)
            for bad in [("-1", "0", "1", "1"), ("0", "0", "0", "8"), ("0", "0", "5000", "5000")]:
                self.assertEqual(subprocess.run([*cli, *bad], capture_output=True, timeout=4).returncode, 2)

    def test_journal_burst_returns_to_idle_rate(self):
        self.assertEqual([journal_idle_delay(n) for n in (0, 1, 4, 5, 5000)],
                         [.01, .02, .16, .2, .2])

    def test_cli_fails_over_to_authenticated_alternate(self):
        cases = [
            (["keypress", "--chord", "shift+tab"], [], bytes.fromhex("19022b"), b"queued\n"),
            (["keypress", "--chord", "ctrl+a"], [], bytes.fromhex("190104"), b"queued\n"),
            (["control-only"], [], b"\x1c", b"control-only\n"),
            (["stop-win64"], [], b"\x1a", b"requested\n"),
            (["status"], [], b"\x01", b"win64-wait=busy\n" * 2048),
            (["reboot"], [], b"\x03", b"rebooting\n"),
            (["pointer", "--position", "4660", "43981", "--button", "release"], [],
             bytes.fromhex("0e1234abcd02"), b"queued\n"),
            (["launch", "derpbird"], [], bytes([9, 1]), b"queued\n"),
            (["launch", "derpbird"], ["--", "https://example.org/"],
             bytes([10, 1, 0, 21]) + b"https://example.org/\0", b"queued\n"),
            (["launch", "camera"], [], bytes([9, 4]), b"queued\n"),
            (["launch", "win64"], ["--", "/native/win64/hello_pe.exe"],
             b"\x0a\x05\x00\x1b/native/win64/hello_pe.exe\0", b"queued\n"),
        ]
        with tempfile.TemporaryDirectory() as tmp, socket.socket() as primary:
            key = bytes(range(32))
            keyfile = Path(tmp) / "key"
            keyfile.write_bytes(key)
            primary.bind(("127.0.0.1", 0))  # Reserve a port without listening.
            for command, arguments, body, reply in cases:
                with self.subTest(command=command), socket.socket() as alternate, ThreadPoolExecutor(1) as pool:
                    alternate.bind(("127.0.0.1", 0))
                    alternate.listen()
                    server = pool.submit(self.serve, alternate, body, key, reply)
                    result = subprocess.run([
                        sys.executable, "-B", CLIENT, f"127.0.0.1:{primary.getsockname()[1]}", *command,
                        "--key", keyfile, "--alternate", f"127.0.0.1:{alternate.getsockname()[1]}",
                        "--timeout", "0.25", *arguments,
                    ], capture_output=True, timeout=4)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    server.result()
                    self.assertEqual(result.stdout, reply)

    def test_reboot_with_lost_reply_is_not_sent_twice(self):
        paths = MonitorPeers([("primary", 1), ("alternate", 2)], bytes(32))
        with patch("remote_control.query_peer", side_effect=EOFError()) as send:
            with self.assertRaises(EOFError):
                paths.query("reboot")
            send.assert_called_once()

    def test_keypress_is_atomic_and_not_retried(self):
        paths = MonitorPeers([("primary", 1), ("alternate", 2)], bytes(32))
        with patch("remote_control.query_peer", side_effect=EOFError()) as send:
            with self.assertRaises(EOFError):
                paths.query("keypress", keypress=bytes([0, 4]))
            send.assert_called_once()

    def test_invalid_keypress(self):
        for chord in ("", "ctrl+", "ctrl+ctrl+a", "alt+unknown", "a+b"):
            result = subprocess.run([sys.executable, "-B", CLIENT, "localhost:1", "keypress",
                                     "--key", "/dev/null", "--chord", chord], capture_output=True)
            self.assertEqual(result.returncode, 2)
            self.assertIn(b"expected a US key", result.stderr)

    def test_cli_rejects_nonpositive_timeout(self):
        for timeout in ("0", "-1"):
            with self.subTest(timeout=timeout):
                result = subprocess.run([sys.executable, "-B", CLIENT, "localhost:1", "status",
                                         "--key", "/dev/null", "--timeout", timeout], capture_output=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn(b"--timeout must be positive", result.stderr)

    def test_journal_records(self):
        header = bytes(range(24))
        self.assertEqual(decode_journal(header + b"\0\x04oopsmessage"), (header + b"message", b"oops"))
        for malformed in (header, header + b"\0\x04x", header + b"\x04\x01" + bytes(1025)):
            with self.assertRaises(ValueError):
                decode_journal(malformed)

    def test_archive_gaps_and_retention(self):
        with tempfile.TemporaryDirectory() as tmp:
            archive = BootArchive(Path(tmp))
            paths = []
            for index in range(4):
                archive.select(bytes([index]) * 16)
                archive.append(2, b"x")
                archive.fatal(b"fault")
                paths.append(archive.path)
                os.utime(archive.path, (100 + index, 100 + index))
            self.assertEqual(set(Path(tmp).glob("*.log")), set(paths[1:]))
            for suffix in (".gaps", ".fatal"):
                self.assertFalse(paths[0].with_suffix(suffix).exists())
            self.assertEqual(paths[-1].with_suffix(".gaps").read_text(), "0 2\n")
            self.assertEqual(paths[-1].read_bytes(), b"\0\0x")


if __name__ == "__main__":
    unittest.main()
