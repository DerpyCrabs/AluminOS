#!/usr/bin/env python3
import sys,unittest
sys.dont_write_bytecode=True
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
import image_oracle as o
class ImageOutput(unittest.TestCase):
 def frame(self,rotation=0,size=1):
  w,h=1024,768;pixels=bytearray(w*h*3)
  for y in range(180//size):
   for x in range(320//size):
    color=((220,40,60),(30,160,80),(30,100,230),(240,190,20))[(y>=90//size)*2+(x>=160//size)]
    xx,yy=(x,y) if rotation==0 else (180//size-1-y,x)
    offset=((200+yy)*w+60+xx)*3;pixels[offset:offset+3]=bytes(color)
  return pixels
 def test_original_and_actual_clockwise_orientation(self):
  original=self.frame();turned=self.frame(90)
  self.assertEqual(o.quadrants(1024,768,original,(48,124,720,484))['bounds'],[60,200,380,380])
  self.assertEqual(o.quadrants(1024,768,turned,(48,124,720,484),90)['bounds'],[60,200,240,520])
  self.assertIsNone(o.quadrants(1024,768,turned,(48,124,720,484)))
  self.assertIsNone(o.quadrants(1024,768,original,(48,124,720,484),90))
 def test_thumbnail_wrong_region_uniform_and_bad_frames_cannot_prove_viewer(self):
  self.assertIsNone(o.quadrants(1024,768,self.frame(size=4),(48,124,720,484)))
  self.assertIsNone(o.quadrants(1024,768,self.frame(),(600,124,400,484)))
  self.assertIsNone(o.quadrants(1024,768,bytes(1024*768*3),(48,124,720,484)))
  self.assertIsNone(o.quadrants(1024,768,b'',(48,124,720,484)))
  self.assertIsNone(o.quadrants(1024,768,self.frame(),(-1,0,720,484)))
if __name__=='__main__':unittest.main()
