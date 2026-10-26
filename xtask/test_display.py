"""Parser unit fixtures, not guest scanout evidence."""
import importlib.util
from pathlib import Path
import unittest
spec = importlib.util.spec_from_file_location('display', Path(__file__).parents[1] / 'scripts/test-display.py')
display = importlib.util.module_from_spec(spec)
spec.loader.exec_module(display)

class PpmTests(unittest.TestCase):
    def test_bounds_and_exact_channels(self):
        pixels = bytearray(1024 * 768 * 3)
        for x, y, rgb in display.SAMPLES:
            offset = (y * 1024 + x) * 3
            pixels[offset:offset+3] = bytes(rgb)
        ppm = b'P6\n# fixture\n1024 768\n255\n' + pixels
        display.verify(ppm)
        for bad in (ppm[:-1], ppm+b'\0', ppm.replace(b'P6', b'P3', 1), ppm.replace(b'1024', b'1023', 1), ppm.replace(b'255', b'256', 1)):
            with self.assertRaises(ValueError): display.verify(bad)
        for x,y,_ in display.SAMPLES:
            changed = bytearray(pixels)
            changed[(y*1024+x)*3+1] ^= 1
            with self.assertRaises(ValueError): display.verify(b'P6\n1024 768\n255\n' + changed)
        for x,y in [(-1,0), (1024,0), (0,768)]:
            with self.assertRaises(ValueError): display.pixel(1024,768,pixels,x,y)
        # Raster-leading whitespace is data, never header to skip.
        pixels[:3] = b'\n #'
        self.assertEqual(display.parse(b'P6\n1024 768\n255\n'+pixels)[2][:3], b'\n #')

if __name__ == '__main__': unittest.main()
