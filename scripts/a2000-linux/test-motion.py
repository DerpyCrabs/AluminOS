"""Synthetic, deterministic motion and negative controls for the gameplay check."""
import json
from pathlib import Path
import random
import tempfile
import unittest

from PIL import Image, ImageChops, ImageFilter

import play
import run
from play_motion import measure


class Motion(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.paths = [Path(tmp.name) / f'cyber-{n}.png' for n in (100, 102, 104)]
        self.window = dict(app_id='cyberpunk2077.exe', visible=True, output_width=960,
                           rect=dict(x=10, y=15, width=643, height=376))
        data = random.Random(1).randbytes(320 * 180)
        self.scene = Image.frombytes('L', (320, 180), data).filter(ImageFilter.GaussianBlur(1.4))

    def captures(self, *offsets):
        for i, (path, shift) in enumerate(zip(self.paths, offsets)):
            scene = ImageChops.offset(self.scene, *shift)
            # Animate the status bar and HUD independently of the scene.
            scene.paste(255, (260, 8, 280 + i * 5, 25))
            frame = Image.new('L', (1920, 1280), 40 * i)
            frame.paste(scene.resize((1280, 720)), (23, 59))
            frame.save(path)
            path.with_suffix('.json').write_text(json.dumps(self.window))

    def test_return_with_slight_vertical_motion(self):
        self.captures((0, 0), (-22, 1), (1, 0))
        result = measure(*self.paths)
        json.dumps(result, allow_nan=False)
        self.assertEqual([result[k]['dx'] for k in ('turn', 'reverse', 'residual')], [-22, 23, 1])

    def test_motion_needs_matching_input_and_live_hardware(self):
        out = Path(self.paths[0]).parent
        guest = out / 'guest'
        guest.mkdir()
        self.paths = [guest / path.name for path in self.paths]
        self.captures((0, 0), (-22, 1), (1, 0))
        events = [dict(sample=100, action='x60', ns=10), dict(sample=102, action='x-60', ns=20)]
        log = out / 'actions.jsonl'
        log.write_text(''.join(json.dumps(e) + '\n' for e in events))
        rows = [f'GA106 VRAM frame={401+i} front={i%2} rgb={run.scanout_rgb(path)}\n'
                f'A2000: CYBERPUNK WINDOW sample={100+i*2}\n' for i, path in enumerate(self.paths)]
        active = 'GA106 KMS frame=402 stamp=96 uploaded_bytes=400\nGA106 GR EXEC fence=0xa204 verified\n'
        serial = rows[0] + active + ''.join(rows[1:])

        def verify(text):
            return play.verify(text, out, run.matched_captures, run.distinct_flip)

        self.assertEqual(verify(serial)['camera']['turn']['dx'], -22)
        for invalid in [active + ''.join(rows), serial.replace('verified', 'failed'),
                        serial.replace('KMS', 'blank'), serial.replace('front=1', 'front=0')]:
            with self.assertRaises(RuntimeError):
                verify(invalid)
        with log.open('a') as stream:
            print(json.dumps(dict(sample=103, action='esc', ns=30)), file=stream)
        with self.assertRaises(RuntimeError):
            verify(serial)

    def test_requires_both_directions_and_return(self):
        for middle, end in [(0, 0), (-24, -48), (24, 0), (-24, -18), (-1, 0)]:
            with self.subTest(middle=middle, end=end):
                self.captures((0, 0), (middle, 0), (end, 0))
                with self.assertRaises(RuntimeError):
                    measure(*self.paths)

    def test_scene_cut_is_not_a_turn(self):
        self.captures((0, 0), (0, 0), (0, 0))
        Image.new('L', (1920, 1280)).save(self.paths[1])
        with self.assertRaises(RuntimeError):
            measure(*self.paths)

    def test_moving_cursor_alone_is_not_a_turn(self):
        self.scene = Image.new('L', (320, 180))
        self.scene.paste(255, (150, 78, 162, 90))
        self.captures((0, 0), (-22, 0), (0, 0))
        with self.assertRaises(RuntimeError):
            measure(*self.paths)

    def test_requires_the_same_visible_game_window(self):
        self.captures((0, 0), (-20, 1), (0, 0))
        metadata = self.paths[1].with_suffix('.json')
        for change in (dict(visible=False), dict(app_id='other'), dict(output_width=0),
                       dict(rect=dict(self.window['rect'], x=12))):
            metadata.write_text(json.dumps(dict(self.window, **change)))
            with self.assertRaises(RuntimeError):
                measure(*self.paths)
        metadata.unlink()
        with self.assertRaises(RuntimeError):
            measure(*self.paths)


if __name__ == '__main__':
    unittest.main()
