"""Small native layout capture controls; actual ARM guests remain required."""
import importlib.util
from pathlib import Path
import sys
sys.dont_write_bytecode=True
import unittest
root=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('layout',root/'scripts/test-shell-layout.py')
layout=importlib.util.module_from_spec(spec);spec.loader.exec_module(layout)
class Rows(unittest.TestCase):
 def frame(self,rgb=None):
  pixels=bytearray(b'\x18\x18\x18'*(640*480))
  if rgb:
   for y in range(218,222):
    for x in range(76,80):pixels[(y*640+x)*3:(y*640+x)*3+3]=bytes(rgb)
  return 640,480,pixels
 def test_actual_content_origin_is_required_after_cascade(self):
  self.assertTrue(layout.library_rows(self.frame((0,200,83)),16,92,608,372))
  self.assertFalse(layout.library_rows(self.frame((0,200,83)),0,76,608,372))
 def test_empty_body_or_unrelated_cyan_icon_cannot_qualify_library_rows(self):
  self.assertFalse(layout.library_rows(self.frame(),16,92,608,372))
  self.assertFalse(layout.library_rows(self.frame((0,140,200)),16,92,608,372))
 def test_outside_scanout_is_not_a_glyph(self):
  self.assertFalse(layout.library_rows(self.frame((0,200,83)),640,480,608,372))
if __name__=='__main__':unittest.main()
