"""Executable controls for the diagnostic transport; no guest execution."""
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('shell_timeout', Path(__file__).resolve().parents[2]/'scripts/shell_timeout.py')
diagnostic = importlib.util.module_from_spec(spec); spec.loader.exec_module(diagnostic)


class TimeoutCapture(unittest.TestCase):
    def test_live_transport_requires_register_values_and_detach(self):
        registers=b'x0             0x40000fec6c0  4398063208128\npc             0xffffffff8021188c\n'
        self.assertFalse(diagnostic.attached_snapshot(b''))
        self.assertFalse(diagnostic.attached_snapshot(registers))
        self.assertFalse(diagnostic.attached_snapshot(b'[Inferior 1 (process 1) detached]\n'))
        self.assertTrue(diagnostic.attached_snapshot(registers+b'[Inferior 1 (process 1) detached]\n'))
        self.assertTrue(diagnostic.attached_snapshot(registers+b'Detaching from program: , process 1\n'))

    def test_read_commands_use_captured_visitor_and_fp_and_detach_last(self):
        commands = diagnostic.commands('/tmp/owned/gdb', {'0': 'X19=0000040000fec6c0 X29=0000040000fec5f0'})
        self.assertIn('x/16gx 0x40000fec6c0', commands)
        self.assertIn('x/24gx 0x40000fec5f0', commands)
        for name in ('ELR_EL1', 'ESR_EL1', 'FAR_EL1', 'SPSR_EL1', 'SP_EL0'):
            self.assertIn('p/x $'+name, commands)
        self.assertEqual(commands[-1], 'detach')
        self.assertFalse(any(c.startswith(('step', 'continue', 'call', 'set $', 'set {')) for c in commands))
        self.assertNotIn('x/16gx', '\n'.join(diagnostic.commands('/tmp/owned/gdb', {})))

    def test_errors_are_retained_and_owned_server_is_closed(self):
        calls = []
        def call(name, arguments): calls.append((name, arguments)); return 'OK'
        def run(argv, **kwargs):
            self.assertEqual(kwargs['timeout'], 18)
            self.assertEqual(argv[:4], ['/usr/bin/gdb', '-nx', '-q', '-batch'])
            return subprocess.CompletedProcess(argv, 1, b'visitor bytes\n', b'unknown register ESR_EL1\n')
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            result = diagnostic.capture(call, directory, out, {}, run)
            self.assertEqual(result['returncode'], 1)
            self.assertEqual((out/'gdb.stderr').read_bytes(), b'unknown register ESR_EL1\n')
            self.assertEqual(calls[-1][1]['command-line'], 'gdbserver none')
            self.assertEqual(json.loads((out/'gdb.json').read_text())['returncode'], 1)

    def test_timeout_keeps_partial_output_and_cleanup(self):
        calls = []
        def call(name, arguments): calls.append(arguments); return 'OK'
        def run(argv, **kwargs): raise subprocess.TimeoutExpired(argv, 18, b'partial', b'error')
        with tempfile.TemporaryDirectory() as directory:
            result = diagnostic.capture(call, directory, Path(directory), {}, run)
            self.assertEqual(result['timeout_seconds'], 18)
            self.assertEqual((Path(directory)/'gdb.stdout').read_bytes(), b'partial')
            self.assertEqual(calls[-1]['command-line'], 'gdbserver none')


if __name__ == '__main__': unittest.main()
