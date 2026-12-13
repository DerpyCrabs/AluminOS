"""Wrapper routing controls. Execute on mind; mocked SSH never starts a guest."""
import os
from pathlib import Path
import subprocess
import tempfile
import shutil
import unittest


ROOT = Path(__file__).resolve().parents[2]


class DispatchTests(unittest.TestCase):
    def test_explicit_gpu_cycles_are_limited_to_supported_runs(self):
        for profile in ('browser-nvidia', 'intel-offscreen'):
            for cycles in ('1', '2'):
                _, calls = self.dispatch('run', '--machine', 'mind', '--case', profile,
                    overrides={'ALUMINOS_VFIO_ESP': '/frozen/fat', 'ALUMINOS_VFIO_CYCLES': cycles})
                self.assertIn('mind', calls)
        for action, profile, cycles in [('build', 'mesa-nvidia', '1'),
                ('run', 'vkquake', '1'), ('run', 'mesa-nvidia', '0'),
                ('run', 'mesa-nvidia', '3')]:
            result, calls = self.dispatch(action, '--machine', 'mind', '--case', profile,
                overrides={'ALUMINOS_VFIO_CYCLES': cycles})
            self.assertEqual(result.returncode, 2)
            self.assertEqual(calls, [])

    def dispatch(self, *arguments, overrides=None):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            # Fail at the first SSH preparation call, after recording which
            # host was selected. No remote checkout, suite or VM is created.
            executable = directory / 'ssh'
            executable.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$UX_DISPATCH_LOG"\nexit 71\n')
            executable.chmod(0o700)
            env = dict(os.environ, PATH=str(directory) + ':' + os.environ['PATH'],
                       UX_DISPATCH_LOG=str(directory / 'calls'))
            env = {key: value for key, value in env.items() if not key.startswith('ALUMINOS_')}
            env.update(overrides or {})
            for folder, files in [('scripts', ('remote.sh','machine_config.py','machines.json','runner-spans.py')),
                                  ('xtask', ('report.py',))]:
                (directory/folder).mkdir()
                for name in files:
                    shutil.copyfile(ROOT/folder/name, directory/folder/name)
            result = subprocess.run(['bash', str(directory / 'scripts/remote.sh'), *arguments],
                                    env=env, capture_output=True, text=True)
            calls = (directory / 'calls').read_text().splitlines() if (directory / 'calls').exists() else []
            return result, calls

    def test_frozen_vfio_run_rejects_ignored_engine_selection_before_ssh(self):
        for profile in ('browser-nvidia', 'intel-offscreen'):
            with self.subTest(profile=profile):
                result, calls = self.dispatch('run', '--machine', 'mind', '--case', profile,
                    overrides={'ALUMINOS_VFIO_ESP': '/frozen/fat',
                               'ALUMINOS_CURRENT_ENGINE': '/new/manifest.json@' + 'a' * 64})
                self.assertEqual(result.returncode, 2)
                self.assertIn('is a build input', result.stderr)
                self.assertEqual(calls, [])

    def test_native_timeout_is_rejected_before_ssh(self):
        for profile in ('vkquake', 'browser-nvidia', 'intel-offscreen'):
            result, calls = self.dispatch('run', '--machine', 'mind', '--case', profile,
                '--timeout', '301', overrides={'ALUMINOS_VFIO_ESP': '/frozen/fat'})
            self.assertEqual(result.returncode, 2)
            self.assertIn('1..300', result.stderr)
            self.assertEqual(calls, [])

    def test_browser_drag_duration_is_rejected_before_ssh(self):
        for duration in ('0', '-1', '120', '240', '99999999999999999999', 'oops', '08'):
            result, calls = self.dispatch('run', '--machine', 'mind', '--case', 'browser-nvidia',
                overrides={'ALUMINOS_VFIO_ESP': '/frozen/fat',
                           'ALUMINOS_VFIO_DRAG_SECONDS': duration})
            self.assertEqual(result.returncode, 2)
            self.assertIn('drag-seconds', result.stderr)
            self.assertEqual(calls, [])

    def test_valid_frozen_browser_run_reaches_mind(self):
        result, calls = self.dispatch('run', '--machine', 'mind', '--case', 'browser-nvidia',
            overrides={'ALUMINOS_VFIO_ESP': '/frozen/fat', 'ALUMINOS_VFIO_DRAG_SECONDS': '30'})
        self.assertIn('mind', calls)
        self.assertNotEqual(result.returncode, 0)  # mocked SSH, no guest

    def test_x86_execution_goes_to_mind(self):
        for action in ('host-test', 'arch-check'):
            with self.subTest(action=action):
                result, calls = self.dispatch(action, '--target', 'x86_64')
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('mind', calls)
                self.assertNotIn('spark-2', calls)

    def test_inventory_selects_build_runner_and_runtime_only_application(self):
        for machine in ('spark-1','spark-2','spark-3','mind'):
            _, calls = self.dispatch('build', '--machine', machine)
            self.assertIn(machine, calls)
        result, calls = self.dispatch('build', '--machine', 'mind', '--case', 'browser-desktop-media')
        self.assertIn('select applications at runtime', result.stderr)
        self.assertEqual(calls, [])

    def test_x86_cannot_override_execution_back_to_a_spark(self):
        result, calls = self.dispatch('host-test', '--target', 'x86_64', '--runner', 'spark-2')
        self.assertEqual(result.returncode, 2)
        self.assertEqual(calls, [])


if __name__ == '__main__':
    unittest.main()
