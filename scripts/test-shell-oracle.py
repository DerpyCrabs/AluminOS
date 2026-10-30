#!/usr/bin/env python3
import unittest
from shell_oracle import fingerprint,match_body
class OracleTests(unittest.TestCase):
 def test_palette_changes_and_legitimate_exclusion_do_not_weaken_equality(self):
  width,height=24,16;regions=[(0,0,24,8),(12,8,12,8)]
  pixels=bytearray(width*height*3)
  for y in range(height):
   for x in range(width):pixels[(y*width+x)*3:(y*width+x)*3+3]=bytes([49,134,255] if x<12 else [252,65,61])
  digest,count=fingerprint(pixels,width,height,regions)
  serial=f'shell-body view=1 source={digest:016x} output={digest:016x} samples={count} nonuniform=true regions={regions}'
  self.assertTrue(match_body(width,height,pixels,serial))
  excluded=pixels[:]
  for y in range(8,16):excluded[y*width*3:y*width*3+12*3]=bytes([27,41,60])*12
  self.assertTrue(match_body(width,height,excluded,serial),'registered popup is outside browser proof')
  self.assertFalse(match_body(width,height,bytes([255])*len(pixels),serial),'white scanout must fail')
  wrong=pixels[:];wrong[:3]=b'\0\0\0';self.assertFalse(match_body(width,height,wrong,serial),'unregistered occlusion must fail')
  self.assertFalse(match_body(width,height,pixels,serial.replace('nonuniform=true','nonuniform=false')),'uniform source cannot prove page content')
 def test_native_mismatch_and_invalid_geometry_rejected(self):
  with self.assertRaisesRegex(ValueError,'pixels differ'):
   match_body(1,1,b'\0'*3,'shell-body view=1 source=0000000000000001 output=0000000000000002 samples=64 nonuniform=true regions=[(0,0,1,1)]')
  with self.assertRaises(ValueError):fingerprint(b'\0'*3,1,1,[(0,0,2,1)])
if __name__=='__main__':unittest.main()
