#!/usr/bin/env python3
"""Deterministic oracle controls only; these do not grant guest acceptance."""
import sys,unittest
sys.dont_write_bytecode=True
from mode_oracle import frame,progress,shell,parse,host_requests,quit_acknowledged
W,H=100,100;VIEW=4
PIXELS=bytes((i*13+i//7)%256 for i in range(W*H*3))
BEFORE='derp-native launch view=4 status=0 producer=1 app=3 reopen=false\nderp-native ready view=4\nsurface-create view=4 width=60 height=30\n'
MARK='output-mode width=100 height=100 viewport=60x30\n'
def proof(kind,view,regions):
 value,count=shell.fingerprint(PIXELS,W,H,regions)
 return f'shell-{kind} view={view} source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions}\n'
BODY=proof('body',VIEW,[(10,50,60,18),(10,68,48,12)])
OVERLAY=proof('overlay',2,[(0,0,100,10),(10,14,60,36),(58,68,12,12)])
HEADER=f'P6\n{W} {H}\n255\n'.encode()
DATA=HEADER+PIXELS
CHANGED=bytearray(DATA);CHANGED[len(HEADER)+(50*W+10)*3]^=1
class Controls(unittest.TestCase):
 def test_fresh_rendered_mode_and_viewport(self):
  self.assertEqual(frame(BEFORE,MARK+BODY+OVERLAY,DATA,W,H,VIEW)['viewport'],[60,30])
  self.assertEqual(frame(BEFORE+BODY,MARK+OVERLAY,DATA,W,H,VIEW)['viewport'],[60,30])
  for before,after,data in [(BEFORE,MARK,DATA),(BEFORE+BODY+OVERLAY,MARK,DATA),(BEFORE+BODY,MARK+BODY.replace('nonuniform=true','nonuniform=false')+OVERLAY,DATA),(BEFORE,MARK+BODY+OVERLAY,bytes(CHANGED)),(BEFORE,MARK+BODY.replace('view=4','view=5')+OVERLAY,DATA),(BEFORE.replace('width=60','width=61'),MARK+BODY+OVERLAY,DATA),(BEFORE.replace('ready view=4','ready view=40'),MARK+BODY+OVERLAY,DATA),(BEFORE,(MARK+BODY+OVERLAY).replace('height=100 viewport','height=101 viewport'),DATA)]:
   with self.subTest(after=after),self.assertRaises(ValueError):frame(before,after,data,W,H,VIEW)
 def test_top_panel_overlap_does_not_shorten_native_viewport(self):
  body=proof('body',VIEW,[(10,40,60,40)])
  overlay=proof('overlay',2,[(0,0,100,40),(10,0,60,36),(58,68,12,12)])
  before=BEFORE.replace('height=30','height=44')
  self.assertEqual(frame(before,MARK+body+overlay,DATA,W,H,VIEW)['viewport'],[60,44])
 def test_subsequent_real_input_and_pcm(self):
  after='physical-input events=key\nderp-native launch view=5 status=0 producer=1 app=4 reopen=false\nderp-native ready view=5\nAUDIO-CONSUMER begin worker=7 rate=48000 channels=2\nAUDIO-CONSUMER end frames=192480 completed=192480 nonzero=383360\n'
  self.assertEqual(progress(BEFORE,after,VIEW)['worker'],7)
  for wrong in [after.replace('physical-input','monitor-input'),after.replace('derp-native ready view=5','derp-native ready view=50'),after.replace('physical-input events=key\n','')+'physical-input events=key\n',after.replace('worker=7','worker=0'),after.replace('completed=192480','completed=192000'),after.replace('nonzero=383360','nonzero=47920'),'\n'.join(reversed(after.splitlines())),after+'derp-native closed view=4 result=Ok(())\n']:
   with self.subTest(wrong=wrong),self.assertRaises(ValueError):progress(BEFORE,wrong,VIEW)
 def test_ppm_requires_exact_bounded_raster(self):
  self.assertEqual(parse(DATA)[:2],(W,H))
  for wrong in [DATA[:-1],DATA+b'x',DATA.replace(b'P6',b'P3',1),DATA.replace(b'255',b'256',1),b'P6\n0 100\n255\n',b'P6\n9000 100\n255\n']:
   with self.subTest(data=wrong[:20]),self.assertRaises(ValueError):parse(wrong)
 def test_actual_host_request_identity_and_order(self):
  rows=['DERP POST /api/desktop/resolve status=200','DERP GET /api/audio/metadata/arm-tone.wav status=200','DERP GET /api/media/arm-tone.wav status=200']
  host_requests('\n'.join(rows))
  for wrong in [rows[::-1],rows[:-1],[r.replace('status=200','status=500') for r in rows],[r.replace('arm-tone.wav','unrelated.wav') for r in rows]]:
   with self.assertRaises(ValueError):host_requests('\n'.join(wrong))
 def test_quit_requires_acknowledgement_and_no_pause(self):
  rows=[{'event':'RESUME'},{'host-command':{'execute':'quit','id':'7'}},{'event':'SHUTDOWN','data':{'reason':'host-qmp-quit'}},{'return':{},'id':'7'}]
  quit_acknowledged(rows)
  for wrong in [[rows[-1]]+rows[:-1],rows[:-1],rows+[{'event':'STOP'}],rows+[{'event':'RESUME'}],rows+[rows[-1]],rows[:2]+[{'event':'SHUTDOWN','data':{'reason':'guest-reset'}}]+rows[3:]]:
   with self.assertRaises(ValueError):quit_acknowledged(wrong)
if __name__=='__main__':unittest.main()
