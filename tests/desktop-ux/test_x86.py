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
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('ux_x86', Path(__file__).with_name('x86.py'))
x86 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(x86)


class AdapterBoundaryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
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


if __name__ == '__main__':
    unittest.main()
