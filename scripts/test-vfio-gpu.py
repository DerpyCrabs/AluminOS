import importlib.util
from pathlib import Path
import unittest
import subprocess
import json
import tempfile
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('vfio', Path(__file__).with_name('vfio-gpu.py'))
v = importlib.util.module_from_spec(spec)
spec.loader.exec_module(v)


class AssignmentTests(unittest.TestCase):
    def test_group_rejects_unrelated_endpoint(self):
        members = {v.GPU: '0x030000', v.AUDIO: '0x040300', '0000:03:01.0': '0x060400'}
        v.validate_members(members)
        with self.assertRaises(RuntimeError):
            v.validate_members(dict(members, **{'0000:05:00.0': '0x010802'}))
        with self.assertRaises(RuntimeError):
            v.validate_members({v.GPU: '0x030000'})

    def test_qmp_nested_bridge_inventory(self):
        self.assertEqual(v.pci_ids([{'devices': [{'pci_bridge': {'devices': [
            {'id': {'vendor': 0x10de, 'device': 0x2531}},
            {'id': {'vendor': 0x10de, 'device': 0x228e}}]}}]}]),
            {(0x10de, 0x2531), (0x10de, 0x228e)})

    def test_reserved_mode_rejects_host_drivers(self):
        with self.assertRaises(RuntimeError):
            v.require_reserved({'drivers': {v.GPU: 'nouveau', v.AUDIO: 'snd_hda_intel'}})
        with self.assertRaises(RuntimeError):
            v.require_reserved({'drivers': {v.GPU: 'vfio-pci', v.AUDIO: 'snd_hda_intel'}})
        v.require_reserved({'drivers': {v.GPU: 'vfio-pci', v.AUDIO: 'vfio-pci'}})

    def test_remote_rejects_unsupported_modes_before_ssh(self):
        script = str(Path(__file__).with_name('remote.sh'))
        for args in [[], ['--target', 'aarch64'],
                     ['--target', 'x86_64', '--case', 'pass'],
                     ['--target', 'x86_64', '--timeout', '301'],
                     ['--target', 'x86_64', '--timeout', 'bad']]:
            result = subprocess.run(['bash', script, 'vfio', *args], capture_output=True)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertNotIn(b'Runner:', result.stdout)

    def test_failed_cycle_retains_failure_outcome(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(v, 'vm', side_effect=RuntimeError('QMP timeout')):
            directory = Path(tmp)/'cycle'
            with self.assertRaisesRegex(RuntimeError, 'QMP timeout'):
                v.run_cycle(directory, 1)
            outcome = json.loads((directory/'outcome.json').read_text())
            self.assertFalse(outcome['success'])
            self.assertEqual(outcome['error'], 'QMP timeout')

    def test_cycle_rejects_loss_of_vfio_ownership(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(v, 'vm'), \
                patch.object(v, 'preflight', return_value={'drivers': {v.GPU: 'nouveau'}}):
            directory = Path(tmp)/'cycle'
            with self.assertRaises(RuntimeError):
                v.run_cycle(directory, 1)
            self.assertFalse(json.loads((directory/'outcome.json').read_text())['success'])

    def test_default_remote_commands_do_not_capture_gpu(self):
        text = Path(__file__).with_name('remote.sh').read_text()
        self.assertIn('if [[ "$2" == vfio || "$2" == vfio-setup ]]; then', text)
        self.assertNotIn('vfio-pci', Path(__file__).parents[1].joinpath('xtask/src/lib.rs').read_text())


if __name__ == '__main__':
    unittest.main()
