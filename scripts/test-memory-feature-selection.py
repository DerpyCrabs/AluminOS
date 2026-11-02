#!/usr/bin/env python3
"""Exercise the real kernel build script's immutable memory-case selection."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
CASES = {
    'CAPACITY': 'Capacity',
    'MALFORMED_TABLE': 'MalformedTable',
    'WRITE_TEXT': 'WriteText',
    'WRITE_RODATA': 'WriteRodata',
    'EXECUTE_DATA': 'ExecuteData',
    'RETIRED_ALIAS': 'RetiredAlias',
}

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
            file = Path(output) / 'platform.rs'
            return result.returncode, file.read_text() if file.exists() else ''

    def test_existing_images_have_no_probe_selection(self):
        for features in [[], ['TEST_FAIL']]:
            code, source = self.run_case(features)
            self.assertEqual(code, 0)
            self.assertNotIn('SELECTED_MEMORY_CASE', source)

    def test_each_case_generates_exact_selection(self):
        for suffix, variant in CASES.items():
            with self.subTest(case=suffix):
                code, source = self.run_case(['TEST_MEMORY', 'TEST_MEMORY_' + suffix])
                self.assertEqual(code, 0)
                self.assertIn('const SELECTED_MEMORY_CASE: memory_probe::Case = memory_probe::Case::' + variant + ';', source)

    def test_post_group_is_closed_and_exclusive(self):
        code, source = self.run_case(['TEST_MEMORY', 'TEST_MEMORY_POST'])
        self.assertEqual(code, 0)
        self.assertIn('SELECTED_MEMORY_CASES', source)
        for variant in ('WriteText', 'WriteRodata', 'ExecuteData', 'RetiredAlias'):
            self.assertIn('memory_probe::Case::'+variant, source)
        for other in ('TEST_MEMORY_CAPACITY', 'TEST_MEMORY_WRITE_TEXT', 'TEST_FAIL', 'TEST_COMPONENT_FATAL', 'TEST_DISPLAY'):
            code, _ = self.run_case(['TEST_MEMORY', 'TEST_MEMORY_POST', other])
            self.assertNotEqual(code, 0)

    def test_component_fatal_is_an_exclusive_image(self):
        code, source = self.run_case(['TEST_COMPONENT_FATAL'])
        self.assertEqual(code, 0)
        self.assertIn('const COMPONENT_FATAL: bool = true;', source)
        for other in (['TEST_FAIL'], ['TEST_MEMORY', 'TEST_MEMORY_CAPACITY']):
            code, _ = self.run_case(['TEST_COMPONENT_FATAL'] + other)
            self.assertNotEqual(code, 0)

    def test_display_is_an_exclusive_image(self):
        code, source = self.run_case(['TEST_DISPLAY'])
        self.assertEqual(code, 0)
        self.assertIn('const DISPLAY_CASE: bool = true;', source)
        for other in (['TEST_FAIL'], ['TEST_COMPONENT_FATAL'], ['TEST_MEMORY', 'TEST_MEMORY_CAPACITY']):
            code, _ = self.run_case(['TEST_DISPLAY'] + other)
            self.assertNotEqual(code, 0)

    def test_ambiguous_or_incomplete_selection_fails_closed(self):
        invalid = [['TEST_MEMORY'], ['TEST_MEMORY_CAPACITY'], ['TEST_MEMORY_POST'],
                   ['TEST_MEMORY', 'TEST_MEMORY_CAPACITY', 'TEST_FAIL']]
        suffixes = list(CASES)
        for i, first in enumerate(suffixes):
            for second in suffixes[i + 1:]:
                invalid.append(['TEST_MEMORY', 'TEST_MEMORY_' + first, 'TEST_MEMORY_' + second])
        for features in invalid:
            with self.subTest(features=features):
                code, source = self.run_case(features)
                self.assertNotEqual(code, 0)
                self.assertNotIn('SELECTED_MEMORY_CASE', source)

if __name__ == '__main__':
    unittest.main()
