"""Wrapper routing controls. Execute on mind; mocked SSH never starts a guest."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]


class DispatchTests(unittest.TestCase):
    def dispatch(self, *arguments):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            # Fail at the first SSH preparation call, after recording which
            # host was selected. No remote checkout, suite or VM is created.
            executable = directory / 'ssh'
            executable.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$UX_DISPATCH_LOG"\nexit 71\n')
            executable.chmod(0o700)
            env = dict(os.environ, PATH=str(directory) + ':' + os.environ['PATH'],
                       UX_DISPATCH_LOG=str(directory / 'calls'))
            env.pop('ALUMINOS_ARM_BROWSER_CANDIDATE', None)
            env.pop('ALUMINOS_X86_SMP_NEGATIVE', None)
            result = subprocess.run(['bash', str(ROOT / 'scripts/remote.sh'), *arguments],
                                    env=env, capture_output=True, text=True)
            calls = (directory / 'calls').read_text().splitlines() if (directory / 'calls').exists() else []
            return result, calls

    def test_x86_execution_goes_to_mind(self):
        for action in ('host-test', 'test', 'arch-check'):
            with self.subTest(action=action):
                result, calls = self.dispatch(action, '--target', 'x86_64')
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('mind', calls)
                self.assertNotIn('spark-2', calls)

    def test_arm_still_uses_sparks_and_x86_build_can_use_sdk(self):
        _, calls = self.dispatch('host-test', '--target', 'aarch64', '--runner', 'spark-1')
        self.assertIn('spark-1', calls)
        _, calls = self.dispatch('build', '--target', 'x86_64')
        self.assertIn('spark-2', calls)

    def test_x86_desktop_build_reaches_the_existing_sdk_runner(self):
        result,calls=self.dispatch('build','--target','x86_64','--case','browser-desktop-media')
        self.assertNotEqual(result.returncode,0)
        self.assertIn('spark-2',calls)

    def test_x86_cannot_override_execution_back_to_a_spark(self):
        result, calls = self.dispatch('host-test', '--target', 'x86_64', '--runner', 'spark-2')
        self.assertEqual(result.returncode, 2)
        self.assertEqual(calls, [])


if __name__ == '__main__':
    unittest.main()
