#!/usr/bin/env python3
"""Actual ARM/KVM shell startup and physical launcher interaction regression."""
import importlib.util
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from shell_oracle import match_body,match_overlay
spec=importlib.util.spec_from_file_location('mode',Path(__file__).with_name('test-gpu-mode.py'))
mode=importlib.util.module_from_spec(spec);spec.loader.exec_module(mode)
def main():
 boot,out=map(lambda p:Path(p).resolve(),sys.argv[1:])
 if not any(p in ('target','artifacts') for p in out.parts):raise ValueError('ignored output required')
 out.mkdir(parents=True,exist_ok=False)
 args=shlex.split((boot/'command.txt').read_text())
 if args[0]=='cd':args=args[3:]
 while '-qmp' in args:
  i=args.index('-qmp');del args[i:i+2]
 args=[a for a in args if a!='-S']
 assert 'aarch64' in args[0] and args[args.index('-accel')+1]=='kvm'
 for i,a in enumerate(args):
  if 'if=pflash' in a and 'readonly=on' not in a:
   source=a.split('file=',1)[1];mode.fresh_arm_vars(boot,out/'VARS.fd');args[i]=a.replace(source,str(out/'VARS.fd'))
 with tempfile.TemporaryDirectory(prefix='aluminos-shell-') as sockets:
  qmp=Path(sockets)/'qmp';args+=['-S','-qmp',f'unix:{qmp},server=on,wait=off']
  (out/'argv.json').write_text(json.dumps(args,indent=2)+'\n')
  with (out/'serial.log').open('wb') as serial,(out/'stderr.log').open('wb') as error:
   process=subprocess.Popen(args,stdout=serial,stderr=error,cwd=out)
   try:
    with mode.connect(qmp,process) as peer,(out/'qmp.jsonl').open('w') as transcript:
     reader=peer.makefile('rb')
     def receive():
      value=json.loads(reader.readline());transcript.write(json.dumps(value)+'\n');transcript.flush();return value
     assert 'QMP' in receive()
     def call(name,arguments=None):
      peer.sendall(json.dumps({'execute':name,'arguments':arguments or {},'id':name}).encode()+b'\n')
      while True:
       value=receive()
       if value.get('id')==name:
        if 'error' in value:raise RuntimeError(value)
        return value['return']
     call('qmp_capabilities');call('cont')
     deadline=time.monotonic()+60
     while True:
      text=(out/'serial.log').read_text(errors='replace')
      if 'TEST FAIL' in text:raise RuntimeError(text[-3000:])
      if 'shell-start status=0' in text:break
      if time.monotonic()>deadline:raise TimeoutError('native shell startup')
      time.sleep(.1)
     def capture(name):
      p=out/name;call('screendump',{'filename':str(p)});header=p.read_bytes().split(b'\n',3)
      assert header[0]==b'P6' and header[2]==b'255'
      w,h=map(int,header[1].split());assert len(header[3])==w*h*3
      return w,h,header[3]
     # Preserve every capture, including frames before the UI finishes mounting.
     deadline=time.monotonic()+20;attempt=0
     while True:
      w,h,pixels=capture(f'start-{attempt}.ppm');attempt+=1
      if match_overlay(w,h,pixels,(out/'serial.log').read_text(errors='replace')):break
      if time.monotonic()>deadline:raise TimeoutError('real EffectWeb panel not rendered')
      time.sleep(.2)
     deadline=time.monotonic()+30;attempt=0
     while True:
      w,h,pixels=capture(f'page-{attempt}.ppm');attempt+=1
      if match_body(w,h,pixels,(out/'serial.log').read_text(errors='replace')):break
      if time.monotonic()>deadline:raise TimeoutError('real populated source/scanout body equality not observed')
      time.sleep(.2)
     call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':round(70*32767/(w-1))}},{'type':'abs','data':{'axis':'y','value':round(20*32767/(h-1))}}]})
     for down in (True,False):call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
     deadline=time.monotonic()+10;attempt=0
     while True:
      w,h,pixels=capture(f'launcher-{attempt}.ppm');attempt+=1;n=(70*w+20)*3
      if match_overlay(w,h,pixels,(out/'serial.log').read_text(errors='replace'),popup=True) and match_body(w,h,pixels,(out/'serial.log').read_text(errors='replace')):break
      if time.monotonic()>deadline:raise TimeoutError('physical launcher click did not render open menu')
      time.sleep(.2)
     def point(x,y):
      call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':round(x*32767/(w-1))}},{'type':'abs','data':{'axis':'y','value':round(y*32767/(h-1))}}]})
     def button(down):call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
     # Close the popup, then drag the actual title mark. Gesture crosses the
     # former title/body boundary and must stay captured by the shell view.
     point(70,20);button(True);button(False);time.sleep(.2)
     point(50,90);button(True);time.sleep(.15);point(70,110);time.sleep(.15);button(False)
     def geometry(name,marker):
      deadline=time.monotonic()+12;attempt=0
      while True:
       width,height,pixels=capture(f'{name}-{attempt}.ppm');attempt+=1
       text=(out/'serial.log').read_text(errors='replace')
       if marker in text:
        after=text.rsplit(marker,1)[1]
        if match_body(width,height,pixels,after) and match_overlay(width,height,pixels,after):return
       if time.monotonic()>deadline:raise TimeoutError(f'physical {name}: {marker}')
       time.sleep(.2)
     geometry('move','shell-bounds id=1 x=52 y=92 width=960 height=640')
     point(1006,726);button(True);time.sleep(.15);point(926,666);time.sleep(.15);button(False)
     geometry('resize','shell-bounds id=1 x=52 y=92 width=880 height=580')
     call('quit');assert process.wait(timeout=10)==0
     (out/'result.txt').write_text('PASS actual ARM/KVM populated retained browser + EffectWeb popup, physical title move and resize\n')
   finally:
    if process.poll() is None:process.kill();process.wait()
 print(f'PASS shell startup/launcher: {out}')
if __name__=='__main__':main()
