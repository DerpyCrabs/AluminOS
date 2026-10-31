#!/usr/bin/env python3
import importlib.util
from pathlib import Path
import sys
import unittest
sys.dont_write_bytecode=True
spec=importlib.util.spec_from_file_location('reference',Path(__file__).with_name('fallback_reference.py'))
reference=importlib.util.module_from_spec(spec);spec.loader.exec_module(reference)
spec=importlib.util.spec_from_file_location('replay',Path(__file__).with_name('replay.py'))
replay=importlib.util.module_from_spec(spec);spec.loader.exec_module(replay)

class FallbackReference(unittest.TestCase):
    def test_studio_endpoints_and_nonidentity_display_transfer(self):
        self.assertEqual(reference.rgb(16,128,128),b'\0\0\0')
        self.assertEqual(reference.rgb(235,128,128),b'\xff\xff\xff')
        self.assertEqual(reference.GAMMA[0],0);self.assertEqual(reference.GAMMA[255],255)
        self.assertEqual(sorted(reference.GAMMA),list(reference.GAMMA))
        self.assertLess(reference.GAMMA[128],128)
    def test_odd_edges_and_exact_frame_extent(self):
        self.assertEqual(reference.centred(bytes([0,255,0]),3,1,4,0),63.75)
        self.assertEqual(reference.render_frame(bytes([16,128,128]),1,1),b'\0\0\0')
        with self.assertRaises(AssertionError):reference.render_frame(bytes([16,128]),1,1)
    def test_range_and_chroma_are_not_ignored(self):
        self.assertNotEqual(reference.rgb(128,128,128),reference.rgb(128,90,240))
        self.assertEqual(reference.rgb(0,128,128),b'\0\0\0')
        self.assertEqual(reference.rgb(255,128,128),b'\xff\xff\xff')
    def test_tighter_colour_limit_and_empty_proof_reject(self):
        colours=[(30,90,180)]*4
        self.assertEqual(replay.strict_colours(colours,colours),0)
        with self.assertRaises(ValueError):replay.strict_colours([(34,90,180)]*4,colours)
        with self.assertRaises(ValueError):replay.strict_colours([],[])

if __name__=='__main__':unittest.main()
