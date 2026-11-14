"""Run on Mind: python3 -m unittest discover -s toolchains/cxx/current -p test_sdk_dependencies.py"""
import tempfile
import unittest
from pathlib import Path
from sdk_dependencies import prepare


class Sources(unittest.TestCase):
    def test_missing_lock_fails_before_running_commands(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            commands = []
            with self.assertRaises(FileNotFoundError):
                prepare(root, root, lambda *args: commands.append(args))
            self.assertEqual(commands, [])

    def test_bad_digest_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'current').mkdir()
            (root / 'downloads').mkdir()
            (root / 'browser-artifacts.lock').write_text('0 meson.tar.gz https://invalid.test/source\n')
            for name in ('web-cpu-artifacts.lock', 'current/dependencies.lock', 'artifacts.lock'):
                (root / name).write_text('')
            (root / 'downloads/meson.tar.gz').write_bytes(b'corrupt')
            with self.assertRaisesRegex(SystemExit, 'Hash mismatch'):
                prepare(root, root, lambda *args: self.fail('unexpected download'))
