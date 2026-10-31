#!/usr/bin/env python3
"""Deterministic oracle controls only; these do not grant guest acceptance."""
import sys,unittest
sys.dont_write_bytecode=True
from mode_oracle import frame,progress,shell,parse,host_requests,quit_acknowledged,backend_fixture,media_frame,capture_partition
W,H=100,100;VIEW=4
PIXELS=bytes((i*13+i//7)%256 for i in range(W*H*3))
BEFORE='derp-native launch view=4 status=0 producer=1 app=3 reopen=false\nderp-native ready view=4\nsurface-create view=4 width=60 height=30\n'
MARK='output-mode width=100 height=100 viewport=60x30\nShell viewport view=4 width=60 height=30\n'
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
  for before,after,data in [(BEFORE,MARK,DATA),(BEFORE+BODY+OVERLAY,MARK,DATA),(BEFORE+BODY,MARK+BODY.replace('nonuniform=true','nonuniform=false')+OVERLAY,DATA),(BEFORE,MARK+BODY+OVERLAY,bytes(CHANGED)),(BEFORE,MARK+BODY.replace('view=4','view=5')+OVERLAY,DATA),(BEFORE.replace('ready view=4','ready view=40'),MARK+BODY+OVERLAY,DATA),(BEFORE,(MARK+BODY+OVERLAY).replace('height=100 viewport','height=101 viewport'),DATA)]:
   with self.subTest(after=after),self.assertRaises(ValueError):frame(before,after,data,W,H,VIEW)
 def test_padded_backing_does_not_substitute_for_page_viewport(self):
  padded=BEFORE.replace('surface-create view=4 width=60 height=30','surface-create view=4 width=90 height=70')
  self.assertEqual(frame(padded,MARK+BODY+OVERLAY,DATA,W,H,VIEW)['viewport'],[60,30])
 def test_requires_fresh_actual_page_viewport_observation(self):
  for changed in [MARK.replace('Shell viewport view=4','Shell viewport view=40'),
                  MARK.replace('Shell viewport view=4 width=60','Shell viewport view=4 width=61'),
                  MARK.split('Shell viewport')[0],
                  MARK+'Shell viewport view=4 width=61 height=30\n']:
   with self.subTest(changed=changed),self.assertRaises(ValueError):frame(BEFORE,changed+BODY+OVERLAY,DATA,W,H,VIEW)
 def test_top_panel_overlap_does_not_shorten_native_viewport(self):
  body=proof('body',VIEW,[(10,40,60,40)])
  overlay=proof('overlay',2,[(0,0,100,40),(10,0,60,36),(58,68,12,12)])
  before=BEFORE.replace('height=30','height=44')
  self.assertEqual(frame(before,MARK.replace('height=30','height=44')+body+overlay,DATA,W,H,VIEW)['viewport'],[60,44])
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
  for wrong in [rows[::-1],rows[:-1],[r.replace('status=200','status=500') for r in rows],[r.replace('status=200','status=2000') for r in rows],[r.replace('arm-tone.wav','unrelated.wav') for r in rows]]:
   with self.assertRaises(ValueError):host_requests('\n'.join(wrong))
 def test_exact_fixture_prevents_three_file_blank_row_click(self):
  rows=[{'path':path,'isDirectory':directory,'type':kind,'size':0 if directory else 29}
        for path,directory,kind in [('Favorites',True,'folder'),('Most Played',True,'folder'),('arm-colors.png',False,'image'),('arm-motion.mp4',False,'video'),('arm-notes.txt',False,'text'),('arm-tone.wav',False,'audio')]]
  backend_fixture({'files':rows})
  for wrong in [rows[:3]+rows[4:],rows[::-1],rows+[rows[-1]],rows[:-1]+[{**rows[-1],'size':0}],rows[:-1]+[{**rows[-1],'type':'text'}]]:
   with self.assertRaises(ValueError):backend_fixture({'files':wrong})
 def test_capture_partition_ends_at_the_checked_frame_not_next_request(self):
  self.assertEqual(capture_partition({'serial_offset':7,'serial_checked_end':10},12,15),(7,10))
  for start,end,next_start,total in [(7,7,12,15),(7,13,12,15),(7,10,16,15),(-1,10,12,15),(7,10.5,12,15)]:
   with self.assertRaises(ValueError):capture_partition({'serial_offset':start,'serial_checked_end':end},next_start,total)
 def test_new_media_pixels_must_show_completed_player(self):
  width,height=1024,768
  pixels=bytearray((i*13+i//7)%256 for i in range(width*height*3))
  def paint(x,y,color):pixels[(y*width+x)*3:(y*width+x)*3+3]=bytes([color])*3
  paint(209,410,0)
  for x,y in [(199,410)]+[(x,371) for x in (245,300,350,400,430)]:paint(x,y,220)
  def record(kind,view,regions,source=pixels):
   value,count=shell.fingerprint(source,width,height,regions)
   return f'shell-{kind} view={view} source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions}\n'
  body=record('body',5,[(48,124,720,484)]);overlay=record('overlay',2,[(0,0,width,40)])
  data=f'P6\n{width} {height}\n255\n'.encode()+pixels
  self.assertTrue(media_frame(body+overlay,data,5)['ended'])
  paint(209,410,220)
  paused=f'P6\n{width} {height}\n255\n'.encode()+pixels
  for serial,raster in [(body+overlay,paused),(body,data),(body.replace('view=5','view=50')+overlay,data),
                        (record('body',5,[])+overlay,data),
                        (body+record('body',5,[(48,124,720,484)],bytearray(len(pixels)))+overlay,data)]:
   with self.assertRaises(ValueError):media_frame(serial,raster,5)
 def test_quit_requires_acknowledgement_and_no_pause(self):
  rows=[{'event':'RESUME'},{'host-command':{'execute':'quit','id':'7'}},{'event':'SHUTDOWN','data':{'reason':'host-qmp-quit'}},{'return':{},'id':'7'}]
  quit_acknowledged(rows)
  for wrong in [[rows[-1]]+rows[:-1],rows[:-1],rows+[{'event':'STOP'}],rows+[{'event':'RESUME'}],rows+[rows[-1]],rows[:2]+[{'event':'SHUTDOWN','data':{'reason':'guest-reset'}}]+rows[3:]]:
   with self.assertRaises(ValueError):quit_acknowledged(wrong)
if __name__=='__main__':unittest.main()
