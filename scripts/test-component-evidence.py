#!/usr/bin/env python3
"""Focused negative checks for the guest component evidence verifier."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('component', Path(__file__).with_name('test-component.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
PREFIX = 'AluminOS: RAM-FS create/write/read/truncate/remove=ok\nAluminOS: COMPONENT begin\n'
CYCLES = ''.join(f'AluminOS: COMPONENT cycle={i} caught=1 drops=3 heap-before=48 heap-after=48 fresh=1 sentinel=1\n' for i in (1, 2))
NORMAL = PREFIX + CYCLES + 'AluminOS: COMPONENT restart=ok\nAluminOS: TEST PASS\n'
FATAL = PREFIX + 'AluminOS: COMPONENT FATAL recursive-panic\nAluminOS: TEST FAIL\n'


class Evidence(unittest.TestCase):
    def test_complete_and_fatal(self):
        module.verify(NORMAL)
        module.verify(FATAL, True)

    def test_missing_or_incomplete_recovery(self):
        for text in ('AluminOS: TEST PASS\n', NORMAL.replace('drops=3', 'drops=2'),
                     NORMAL.replace('heap-after=48', 'heap-after=64'),
                     NORMAL.replace('fresh=1', 'fresh=0'), NORMAL + CYCLES,
                     NORMAL.replace('cycle=2', 'cycle=1'), FATAL):
            with self.subTest(text=text), self.assertRaises((AssertionError, ValueError)):
                module.verify(text)

    def test_false_fatal(self):
        for text in (NORMAL, FATAL.replace('TEST FAIL', 'TEST PASS'),
                     FATAL.replace('recursive-panic', 'outside-boundary')):
            with self.subTest(text=text), self.assertRaises(AssertionError):
                module.verify(text, True)


if __name__ == '__main__':
    unittest.main()
