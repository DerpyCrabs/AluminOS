#!/usr/bin/env python3
"""Negative controls do not grant guest close/reopen or video acceptance."""
import array,math,sys,time,unittest,wave
from pathlib import Path
sys.dont_write_bytecode=True
from handoff_oracle import identity,waveform
ROOT=Path(__file__).resolve().parents[2];OUTPUT=ROOT/'target/desktop-media-handoff-tests'/str(time.time_ns())
SERIAL='''derp-native launch view=3 status=0 producer=1 app=2 reopen=false
derp-native launch view=4 status=0 producer=1 app=3 reopen=false
derp-native ready view=4
AUDIO-CONSUMER begin worker=170 rate=48000 channels=2
Shell retirement cancel view=4 requests=1 controllers=5
Shell retirement collected view=4
AUDIO-CONSUMER discard worker=170 pending=0 frames=51840
AUDIO-CONSUMER end frames=51840 completed=51840 nonzero=103506
AUDIO-CONSUMER close worker=170 frames=51840 completed=51840
Shell retirement barrier view=4
derp-native closed view=4 result=Ok(())
derp-native launch view=5 status=0 producer=1 app=3 reopen=true
derp-native ready view=5
AUDIO-CONSUMER begin worker=1386 rate=48000 channels=2
AUDIO-CONSUMER end frames=192000 completed=192000 nonzero=383360
'''
def sound(name,seconds,frequency=440,opposite=True):
 path=OUTPUT/(name+'.wav');data=array.array('h')
 for i in range(round(seconds*44100)):
  a=round(8192*math.sin(2*math.pi*frequency*i/44100));data.extend((a,-a if opposite else a))
 if sys.byteorder!='little':data.byteswap()
 with wave.open(str(path),'wb') as w:w.setnchannels(2);w.setsampwidth(2);w.setframerate(44100);w.writeframes(data.tobytes())
 return path
class Controls(unittest.TestCase):
 @classmethod
 def setUpClass(cls):OUTPUT.mkdir(parents=True)
 def test_identity_and_order(self):
  self.assertEqual(identity(SERIAL)['new_view'],5)
  for wrong in (SERIAL.replace('app=3 reopen=true','app=4 reopen=true'),SERIAL.replace('view=5','view=4'),SERIAL.replace('worker=1386','worker=170'),SERIAL.replace('worker=170','worker=0'),SERIAL.replace('ready view=5','ready view=50'),SERIAL.replace('completed=192000','completed=191520'),SERIAL.replace('nonzero=383360','nonzero=47920'),SERIAL.replace('Shell retirement barrier view=4',''),SERIAL.replace('Shell retirement collected view=4',''),SERIAL.replace('AUDIO-CONSUMER close worker=170 frames=51840 completed=51840','')):
   with self.subTest(wrong=wrong),self.assertRaises(ValueError):identity(wrong)
 def test_reordered_retirement(self):
  lines=SERIAL.splitlines();lines[5],lines[9]=lines[9],lines[5]
  with self.assertRaises(ValueError):identity('\n'.join(lines))
 def test_audio_must_retire_before_view_barrier_and_removal(self):
  close='AUDIO-CONSUMER close worker=170 frames=51840 completed=51840'
  for after in ('Shell retirement barrier view=4','derp-native closed view=4 result=Ok(())'):
   lines=SERIAL.splitlines();lines.remove(close);lines.insert(lines.index(after)+1,close)
   with self.subTest(after=after),self.assertRaises(ValueError):identity('\n'.join(lines))
 def test_waveform_extent_and_identity(self):
  self.assertGreater(waveform(sound('whole',5.08),103506)['audible_frames'],190000)
  for name,seconds,frequency,opposite in (('only-new',4,440,True),('lost-new',4.5,440,True),('extra-new',6,440,True),('wrong-tone',5.08,1000,True),('same-channel',5.08,440,False)):
   with self.subTest(name=name),self.assertRaises(ValueError):waveform(sound(name,seconds,frequency,opposite),103506)
if __name__=='__main__':unittest.main()
