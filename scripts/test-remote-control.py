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

from remote_control import BootArchive, MonitorPeers, decode_journal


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

    def test_cli_fails_over_to_authenticated_alternate(self):
        cases = [
            (["status"], [], b"\x01", b"ready\n"),
            (["reboot"], [], b"\x03", b"rebooting\n"),
            (["pointer", "--position", "4660", "43981", "--button", "release"], [],
             bytes.fromhex("0e1234abcd02"), b"queued\n"),
            (["launch", "vkquake"], ["--", "-game", "id1"],
             b"\x0a\x03\x00\x0a-game\0id1\0", b"queued\n"),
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
