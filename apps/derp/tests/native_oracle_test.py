"""Reject wrong-view readiness and repeated-request substitutes for a module graph."""
import sys
sys.dont_write_bytecode = True
import importlib.util
from pathlib import Path
import unittest
import zlib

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

class NativeReopen(unittest.TestCase):
    def test_completed_close_preserves_app_and_allocates_fresh_view(self):
        opened = 'derp-native launch view=4 status=0 producer=1 app=3 reopen=false\n'
        closed = 'derp-native closed view=4 result=Ok(())\n'
        reopened = 'derp-native launch view=5 status=0 producer=1 app=3 reopen=true\n'
        self.assertEqual(oracle.reopen_identity(opened + closed + reopened, 4), (3, 5))
        for serial in [opened + reopened, opened + reopened + closed,
                       opened + closed + reopened.replace('app=3', 'app=4'),
                       opened + closed + reopened.replace('view=5', 'view=4'),
                       opened + closed + reopened.replace('reopen=true', 'reopen=false'),
                       opened + closed.replace('view=4 ', 'view=40 ') + reopened]:
            self.assertIsNone(oracle.reopen_identity(serial, 4), serial)

class NativeText(unittest.TestCase):
    def test_authenticated_glyph_fixture_matches_and_changed_glyphs_do_not(self):
        glyphs = zlib.decompress((Path(__file__).parent/'fixtures/arm-notes-glyphs.rgb.zlib').read_bytes())
        left, top, right, bottom = oracle.TEXT_REGION
        stride = (right-left)*3
        self.assertEqual(len(glyphs), stride*(bottom-top))
        pixels = bytearray(1024*768*3)
        for row, y in enumerate(range(top,bottom)):
            pixels[(y*1024+left)*3:(y*1024+right)*3] = glyphs[row*stride:(row+1)*stride]
        self.assertTrue(oracle.text_content_rendered(1024,768,pixels))
        pixels[(top*1024+left)*3] ^= 1
        self.assertFalse(oracle.text_content_rendered(1024,768,pixels))

    def test_plain_or_malformed_frames_cannot_prove_document_content(self):
        self.assertFalse(oracle.text_content_rendered(800, 600, bytes(800 * 600 * 3)))
        self.assertFalse(oracle.text_content_rendered(1024, 768, b''))
        for color in (0, 24, 255):
            self.assertFalse(oracle.text_content_rendered(1024, 768, bytes([color]) * (1024 * 768 * 3)))

if __name__ == '__main__':
    unittest.main()
