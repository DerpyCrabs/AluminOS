"""Filled input regression and strict current-frame launcher controls."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import unittest
import zlib
import oracle

HERE=Path(__file__).resolve().parent
META=json.loads((HERE/'fixtures/launcher-filled-url.json').read_text())
BACKGROUND=b'\x11\x1d\x2e'
BORDER=b'\x3a\x50\x6f'


class Canvas:
    def __init__(self,panel=True):
        self.width,self.height=720,540
        self.pixels=bytearray(b'\x12\x1a\x26'*(self.width*self.height))
        if panel:self.fill(14,53,340,440,b'\x1b\x29\x3c')
    def fill(self,x,y,w,h,color):
        for row in range(y,y+h):
            self.pixels[(row*self.width+x)*3:(row*self.width+x+w)*3]=color*w
    def input(self,x=40,y=378,w=247,h=39,filled=False,background=BACKGROUND):
        self.fill(x+1,y+1,w-2,h-2,background)
        for edge in [y,y+h-1]:self.fill(x+5,edge,w-10,1,BORDER)
        for edge in [x,x+w-1]:self.fill(edge,y+5,1,h-10,BORDER)
        if filled:self.fill(x+10,y+17,w-20,9,b'\xe6\xee\xf9')
        return self
    def frame(self):return self.width,self.height,bytes(self.pixels)


class LauncherLocator(unittest.TestCase):
    def test_retained_native_crop_locates_filled_input_without_changing_pixels(self):
        rgb=zlib.decompress((HERE/'fixtures/launcher-filled-url.rgb.zlib').read_bytes())
        self.assertEqual(hashlib.sha256(rgb).hexdigest(),META['rgb_sha256'])
        x,y,w,h=META['crop'];self.assertEqual(len(rgb),w*h*3)
        canvas=Canvas()
        for row in range(h):
            canvas.pixels[((y+row)*canvas.width+x)*3:((y+row)*canvas.width+x+w)*3]=rgb[row*w*3:(row+1)*w*3]
        frame=canvas.frame();before=hashlib.sha256(frame[2]).hexdigest()
        self.assertEqual(oracle.launcher_address(frame),tuple(META['expected_input']))
        self.assertEqual(hashlib.sha256(frame[2]).hexdigest(),before)

    def test_empty_and_filled_input_have_identical_measured_geometry(self):
        for filled in [False,True]:
            self.assertEqual(oracle.launcher_address(Canvas().input(filled=filled).frame()),(41,379,245,37))

    def test_blank_frame_and_panel_without_input_reject(self):
        for canvas in [Canvas(panel=False),Canvas()]:
            with self.assertRaises(ValueError):oracle.launcher_address(canvas.frame())

    def test_background_rectangle_is_not_an_actual_bordered_input(self):
        canvas=Canvas();canvas.fill(41,379,245,37,BACKGROUND)
        with self.assertRaises(ValueError):oracle.launcher_address(canvas.frame())

    def test_ambiguous_vertical_or_horizontal_inputs_reject(self):
        for canvas in [Canvas().input(y=338).input(y=442),
                       Canvas().input(x=40,w=120).input(x=200,w=120)]:
            with self.assertRaises(ValueError):oracle.launcher_address(canvas.frame())

    def test_wrong_region_or_missing_current_launcher_reject(self):
        for canvas in [Canvas().input(x=400),Canvas().input(y=260),Canvas(panel=False).input()]:
            with self.assertRaises(ValueError):oracle.launcher_address(canvas.frame())
        oracle.launcher_address(Canvas().input().frame())
        with self.assertRaises(ValueError):oracle.launcher_address(Canvas().frame())

    def test_wrong_palette_or_open_border_reject(self):
        canvas=Canvas().input(background=b'\x11\x1d\x2f')
        with self.assertRaises(ValueError):oracle.launcher_address(canvas.frame())
        canvas=Canvas().input();canvas.fill(45,416,237,1,b'\x1b\x29\x3c')
        with self.assertRaises(ValueError):oracle.launcher_address(canvas.frame())

    @unittest.skipUnless(os.environ.get('ALUMINOS_LAUNCHER_CAPTURE'),'explicit retained Memory05 capture required')
    def test_exact_retained_launcher154_old_false_new_true(self):
        capture=Path(os.environ['ALUMINOS_LAUNCHER_CAPTURE'])
        data=capture.read_bytes();self.assertEqual(hashlib.sha256(data).hexdigest(),META['source_sha256'])
        old=Path(os.environ.get('ALUMINOS_LAUNCHER_OLD_ORACLE',HERE.parents[1]/'target/memory05-source01/source/tests/desktop-ux/oracle.py'))
        self.assertEqual(hashlib.sha256(old.read_bytes()).hexdigest(),META['old_oracle_sha256'])
        spec=importlib.util.spec_from_file_location('frozen_launcher_oracle',old)
        legacy=importlib.util.module_from_spec(spec);spec.loader.exec_module(legacy)
        frame=oracle.parse_ppm(data);self.assertEqual(list(frame[:2]),META['source_geometry'])
        self.assertTrue(legacy.launcher_open(frame))
        with self.assertRaisesRegex(ValueError,'no unique'):legacy.launcher_address(frame)
        self.assertEqual(oracle.launcher_address(frame),tuple(META['expected_input']))


if __name__=='__main__':unittest.main()
