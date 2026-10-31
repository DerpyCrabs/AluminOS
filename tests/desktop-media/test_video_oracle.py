#!/usr/bin/env python3
"""Oracle controls are synthetic scanouts, never guest video acceptance."""
import sys
import time
import unittest
from pathlib import Path
sys.dont_write_bytecode = True
from prepare_video import frame
from video_oracle import qualify

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / 'target/desktop-video-oracle-tests' / str(time.time_ns())


class Controls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        OUTPUT.mkdir(parents=True)
        cls.reference = OUTPUT / 'reference.rgb'
        cls.reference.write_bytes(b''.join(frame(i) for i in range(32)))
        cls.images = []
        for phase in range(4):
            pixels = bytearray(1024 * 768 * 3)
            source = frame(phase * 8)
            for y in range(405):
                for x in range(720):
                    a = ((y * 180 // 405) * 320 + x * 320 // 720) * 3
                    b = ((y + 126) * 1024 + x + 48) * 3
                    pixels[b:b + 3] = source[a:a + 3]
            path = OUTPUT / f'phase{phase}.ppm'
            path.write_bytes(b'P6\n1024 768\n255\n' + pixels)
            cls.images.append(path)
        cls.black = OUTPUT / 'black.ppm'
        cls.black.write_bytes(b'P6\n1024 768\n255\n' + bytes(1024 * 768 * 3))

    def test_three_ordered_phases(self):
        self.assertEqual([r['phase'] for r in qualify(self.images[:3], self.reference)], [0, 1, 2])

    def test_black_static_and_wrong_order(self):
        for captures in ([self.black] * 4, [self.images[0]] * 4,
                         self.images[:2], list(reversed(self.images)),
                         self.images + self.images[:1]):
            with self.subTest(captures=captures), self.assertRaises(ValueError):
                qualify(captures, self.reference)

    def test_bad_reference_or_bounds(self):
        with self.assertRaises(ValueError):
            qualify(self.images, self.reference, rect=(900, 700, 720, 405))
        short = OUTPUT / 'short.rgb'
        short.write_bytes(self.reference.read_bytes()[:320 * 180 * 3])
        with self.assertRaises(ValueError):
            qualify(self.images, short)


if __name__ == '__main__':
    unittest.main()
