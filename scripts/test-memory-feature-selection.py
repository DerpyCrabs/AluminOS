#!/usr/bin/env python3
"""Standalone diagnostic selections must pass through system composition admission."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
class Selection(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory(prefix='aluminos-feature-selection-')
        cls.binary = Path(cls.directory.name) / 'build-script'
        subprocess.run(['rustup', 'run', 'nightly-2026-10-26', 'rustc',
                        '--edition=2024', str(ROOT / 'kernel/build.rs'),
                        '-o', str(cls.binary)], check=True)

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def run_case(self, features):
        with tempfile.TemporaryDirectory(dir=self.directory.name) as output:
            env = {k: v for k, v in os.environ.items() if not k.startswith('CARGO_FEATURE_')}
            env.update(TARGET='aarch64-unknown-none',
                       CARGO_MANIFEST_DIR=str(ROOT / 'kernel'), OUT_DIR=output)
            env.update({f'CARGO_FEATURE_{f}': '1' for f in features})
            result = subprocess.run([str(self.binary)], env=env, capture_output=True, text=True)
            return result

    def test_standalone_diagnostics_require_the_system_image(self):
        for features in (['TEST_MEMORY', 'TEST_MEMORY_POST'],
                         ['TEST_MEMORY', 'TEST_MEMORY_CAPACITY'],
                         ['TEST_COMPONENT_FATAL'], ['TEST_DISPLAY']):
            with self.subTest(features=features):
                result = self.run_case(features)
                self.assertNotEqual(result.returncode, 0)
                self.assertTrue(any(f'kernel build feature {feature} would change the system image'
                                    in result.stderr for feature in features), result.stderr)

if __name__ == '__main__':
    unittest.main()
