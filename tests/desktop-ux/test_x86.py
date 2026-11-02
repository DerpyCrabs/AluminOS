#!/usr/bin/env python3
"""Run only on the assigned remote x86 host; no VM or personal desktop use."""
import importlib.util
import json
import os
import socket
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import patch, Mock

spec = importlib.util.spec_from_file_location('ux_x86', Path(__file__).with_name('x86.py'))
x86 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(x86)


class AdapterBoundaryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        x86.require_mind_lane()

    def test_desktop_defaults_to_four_virtual_cpus_and_can_exercise_one(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'uart.args').write_text('')
            with patch.object(x86, 'command_prefix', return_value=['qemu']):
                for cpus in (1, 4):
                    command = x86.build_command(root, root, root, 1920, 1080, cpus=cpus)
                    self.assertEqual(command[command.index('-smp') + 1], str(cpus))
                command = x86.build_command(root, root, root, 1920, 1080)
                self.assertEqual(command[command.index('-smp') + 1], '4')
                for cpus in (0, -1, 65, True):
                    with self.assertRaises(ValueError):
                        x86.build_command(root, root, root, 1920, 1080, cpus=cpus)

    def test_failure_snapshot_resumes_guest_and_preserves_first_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            session = x86.Session.__new__(x86.Session)
            session.run = Path(directory)
            session.call = Mock(side_effect=lambda command, *args: [{'cpu-index': 0}, {'cpu-index': 1}] if command == 'query-cpus-fast' else ('RSP=0000040000ffdc20' if args and args[0]['command-line'] == 'info registers' else 'register/stack data'))
            session.capture = Mock(side_effect=RuntimeError('capture failed'))
            session.diagnostic_state('image-open')
            saved = json.loads((session.run / 'failure-state.json').read_text())
            self.assertEqual(saved['action'], 'image-open')
            self.assertEqual(saved['stack'], 'register/stack data')
            self.assertIn('capture failed', saved['error'])
            self.assertEqual([cpu['index'] for cpu in saved['cpus']], [0, 1])
            session.call.assert_any_call('human-monitor-command', {'command-line': 'x /192gx 0x0000040000ffdc20', 'cpu-index': 1})
            self.assertEqual(session.call.call_args.args, ('cont',))
            session.call.reset_mock()
            session.diagnostic_state('later failure')
            session.call.assert_not_called()

    def test_dead_guest_does_not_interrupt_socket_cleanup(self):
        qmp=x86.Qmp.__new__(x86.Qmp)
        qmp.stream=Mock();qmp.stream.close.side_effect=BrokenPipeError()
        qmp.socket=Mock()
        qmp.close()
        qmp.socket.close.assert_called_once()

    def test_only_assigned_mind_checkouts_are_admitted(self):
        for checkout in ('AluminOS-mind', 'AluminOS-build', 'AluminOS-platform-20261031-d4420fc8'):
            source = '/home/crab/Projects/' + checkout + '/tests/desktop-ux/x86.py'
            with patch.object(x86, '__file__', source), patch.object(x86.socket, 'gethostname', return_value='lunarempire'), patch.object(x86.platform, 'machine', return_value='x86_64'):
                x86.require_mind_lane()
        for host, machine, checkout in (
            ('spark-a862', 'x86_64', 'AluminOS-mind'),
            ('lunarempire', 'aarch64', 'AluminOS-mind'),
            ('lunarempire', 'x86_64', 'AluminOS-other'),
            ('lunarempire', 'x86_64', 'AluminOS-platform-20261031-abcdefgh'),
            ('lunarempire', 'x86_64', 'AluminOS-platform-20261031-d4420fc8-extra'),
            ('lunarempire', 'x86_64', 'AluminOS-platform-20261101-d4420fc8'),
        ):
            with patch.object(x86, '__file__', '/home/crab/Projects/' + checkout + '/tests/desktop-ux/x86.py'), patch.object(x86.socket, 'gethostname', return_value=host), patch.object(x86.platform, 'machine', return_value=machine):
                with self.assertRaises(RuntimeError):
                    x86.require_mind_lane()

    def peer(self, path, responses, errors):
        try:
            with socket.socket(socket.AF_UNIX) as listener:
                listener.bind(str(path))
                listener.listen()
                self.ready.set()
                with listener.accept()[0] as connection, connection.makefile('rwb') as stream:
                    stream.write(b'{"QMP":{"version":{},"capabilities":[]}}\n')
                    stream.flush()
                    for response in responses:
                        request = json.loads(stream.readline())
                        stream.write(b'{"event":"DEVICE_DELETED","data":{"device":"unrelated"}}\n')
                        stream.write(json.dumps(dict(response, id=request['id'])).encode() + b'\n')
                        stream.flush()
        except BaseException as error:
            errors.append(error)
            self.ready.set()

    def exchange(self, responses, check):
        with tempfile.TemporaryDirectory(prefix='ux-qmp-boundary-') as directory:
            path = Path(directory)
            errors = []
            self.ready = threading.Event()
            worker = threading.Thread(target=self.peer, args=(path / 'qmp', responses, errors))
            worker.start()
            self.assertTrue(self.ready.wait(5))
            qmp = None
            try:
                qmp = x86.Qmp(path / 'qmp', path / 'qmp.jsonl')
                check(qmp)
            finally:
                if qmp:
                    qmp.close()
                worker.join(timeout=5)
            self.assertFalse(worker.is_alive())
            self.assertEqual(errors, [])
            self.assertIn('DEVICE_DELETED', (path / 'qmp.jsonl').read_text())

    def test_async_events_do_not_count_as_own_command_completion(self):
        self.exchange([{'return': {}}, {'return': {'running': True}}],
                      lambda qmp: self.assertEqual(qmp.call('query-status'), {'running': True}))

    def test_command_error_is_not_silent_success(self):
        def check(qmp):
            with self.assertRaises(RuntimeError):
                qmp.call('input-send-event', {'events': []})
        self.exchange([{'return': {}}, {'error': {'class': 'GenericError', 'desc': 'rejected'}}], check)

    def test_guest_environment_excludes_personal_surfaces_and_loader_injection(self):
        keys = ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS', 'LD_PRELOAD', 'LD_LIBRARY_PATH', 'LD_AUDIT')
        with patch.dict(os.environ, {key: 'do-not-use' for key in keys}):
            self.assertTrue(all(key not in x86.environment() for key in keys))

    def test_all_native_launches_request_zero_firmware_wait(self):
        with patch.object(x86._provision, 'verify', return_value={'interpreter': 'lib/loader'}):
            args = x86.command_prefix('/owned/bundle')
        self.assertEqual(args[-2:], ['-boot', 'menu=on,splash-time=0'])
        self.assertEqual(args.count('-boot'), 1)


if __name__ == '__main__':
    unittest.main()
