"""Reject wrong-view readiness and repeated-request substitutes for a module graph."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('native_oracle', Path(__file__).resolve().parents[1] / 'native_oracle.py')
oracle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oracle)

def modules(count=10):
    return ''.join(f'DERP GET /assets/module-{i}.js status=200\n' for i in range(count))

class NativeLaunch(unittest.TestCase):
    def test_ready_belongs_to_exact_native_view(self):
        self.assertTrue(oracle.launch_prerequisites('derp-native ready view=3\n', modules(), 3))
        for serial in ['derp-native ready view=30\n', 'derp-native ready view=3.5\n', 'derp-native ready view=4\n', 'derp-native launch view=3 status=0 producer=1\n']:
            self.assertFalse(oracle.launch_prerequisites(serial, modules(), 3), serial)
        self.assertFalse(oracle.launch_prerequisites('derp-native ready view=1\n', modules(), 1))

    def test_successful_distinct_modules_and_transport_admission(self):
        serial = 'derp-native ready view=3\n'
        for requests in [modules(9), modules(9) + 'DERP GET /assets/module-0.js status=200\n' * 10,
                         modules(9) + 'DERP GET /assets/module-9.js status=404\n']:
            self.assertFalse(oracle.launch_prerequisites(serial, requests, 3))
        self.assertFalse(oracle.launch_prerequisites(serial + 'https start error=Capacity\n', modules(), 3))
        self.assertEqual(len(oracle.module_assets(modules() + modules())), 10)

if __name__ == '__main__':
    unittest.main()
