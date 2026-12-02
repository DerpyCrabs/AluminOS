import os
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from target_nak_c import mesa_jobs


class MesaJobsTest(unittest.TestCase):
    def test_runner_cpu_count(self):
        for cpus, expected in [(None, 4), (16, 16), (20, 20), (128, 64)]:
            with self.subTest(cpus=cpus), patch.dict(os.environ, clear=True), patch('os.cpu_count', return_value=cpus):
                self.assertEqual(mesa_jobs(), expected)

    def test_override(self):
        for value, expected in [('0', 1), ('7', 7), ('100', 64)]:
            with self.subTest(value=value), patch.dict(os.environ, ALUMINOS_MESA_JOBS=value):
                self.assertEqual(mesa_jobs(), expected)
