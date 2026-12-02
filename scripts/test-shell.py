#!/usr/bin/env python3
"""Actual ARM/KVM shell startup and physical launcher interaction regression."""
import importlib.util
import json
import re
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
sys.dont_write_bytecode = True
import tempfile
import time
from shell_oracle import match_body,match_overlay,retired
spec=importlib.util.spec_from_file_location('mode',Path(__file__).with_name('test-gpu-mode.py'))
mode=importlib.util.module_from_spec(spec);spec.loader.exec_module(mode)
def main():
 boot,out=map(lambda p:Path(p).resolve(),sys.argv[1:3]);application='--application' in sys.argv[3:]
 if not any(p in ('target','artifacts') for p in out.parts):raise ValueError('ignored output required')
 out.mkdir(parents=True,exist_ok=False)
 clock=(boot/'clock-prelaunch.txt').read_text()
 anchors=re.findall(r'^window-start=(\d+)$',clock,re.M)
 if len(anchors)!=1:raise ValueError('one authenticated frozen launch clock required')
 age=time.time()-int(anchors[0]);(out/'launch-age.txt').write_text(f'anchor={anchors[0]}\nage-seconds={age:.6f}\n')
 if not 0<=age<=285:raise ValueError('frozen launch clock is stale for the 300-second guest admission; build a fresh image')
 fixture=None;fixture_log=None
 if application:
  directory=out/'https';shutil.copytree(boot/'https',directory)
  (directory/'ready').unlink(missing_ok=True)
  fixture_log=(out/'fixture.log').open('wb')
  fixture=subprocess.Popen(['python3',str(Path(__file__).resolve().parents[1]/'xtask/https_fixture.py'),'serve_browser',str(directory)],stdout=fixture_log,stderr=subprocess.STDOUT)
  deadline=time.monotonic()+5
  while not (directory/'ready').exists():
   if fixture.poll() is not None:raise RuntimeError('private fixture failed; see fixture.log (no existing listener is changed)')
   if time.monotonic()>deadline:fixture.terminate();fixture.wait();raise TimeoutError('private fixture readiness')
   time.sleep(.02)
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
      request={'execute':name,'arguments':arguments or {},'id':name}
      transcript.write(json.dumps({'send':request})+'\n');transcript.flush()
      peer.sendall(json.dumps(request).encode()+b'\n')
      while True:
       value=receive()
       if value.get('id')==name:
        if 'error' in value:raise RuntimeError(value)
        return value['return']
     call('qmp_capabilities');call('cont')
     deadline=time.monotonic()+60;next_debug=time.monotonic()+15;debug=0
     while True:
      text=(out/'serial.log').read_text(errors='replace')
      if 'TEST FAIL' in text:raise RuntimeError(text[-3000:])
      if 'shell-start status=0' in text:break
      if time.monotonic()>next_debug:
       (out/f'boot-registers-{debug}.txt').write_text(call('human-monitor-command',{'command-line':'info registers'}));debug+=1;next_debug=time.monotonic()+15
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
      text=(out/'serial.log').read_text(errors='replace')
      colors={pixels[(y*w+x)*3:(y*w+x)*3+3] for y in range(130,180) for x in range(50,500)} if application else set()
      if (application and len(colors)>8 and '"readyState":"complete"' in text) or (not application and match_body(w,h,pixels,text)):break
      if time.monotonic()>deadline:raise TimeoutError('real populated source/scanout body equality not observed')
      time.sleep(.2)
     call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':round(70*32767/(w-1))}},{'type':'abs','data':{'axis':'y','value':round(20*32767/(h-1))}}]})
     for down in (True,False):call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
     deadline=time.monotonic()+10;attempt=0
     while True:
      w,h,pixels=capture(f'launcher-{attempt}.ppm');attempt+=1;n=(70*w+20)*3
      if match_overlay(w,h,pixels,(out/'serial.log').read_text(errors='replace'),popup=True) and (application or match_body(w,h,pixels,(out/'serial.log').read_text(errors='replace'))):break
      if time.monotonic()>deadline:raise TimeoutError('physical launcher click did not render open menu')
      time.sleep(.2)
     def point(x,y):
      call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':round(x*32767/(w-1))}},{'type':'abs','data':{'axis':'y','value':round(y*32767/(h-1))}}]})
     def button(down):call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
     if application:
      native_spec=importlib.util.spec_from_file_location('native_oracle',Path(__file__).resolve().parents[1]/'tests/desktop-media/native_oracle.py')
      native=importlib.util.module_from_spec(native_spec);native_spec.loader.exec_module(native)
      point(180,310);button(True);button(False)
      def app_ready(name,expected):
       deadline=time.monotonic()+40;attempt=0
       while True:
        width,height,pixels=capture(f'{name}-{attempt}.ppm');attempt+=1
        text=(out/'serial.log').read_text(errors='replace')
        marker=f'derp-native launch view={expected} status=0 producer=1'
        if marker in text:
         requests=(out/'fixture.log').read_text(errors='replace')
         # Match the inspected real FileText cyan icon in this fixed fixture:
         # retained body/ready can precede asynchronous file-row mounting.
         row=sum(1 for y in range(282,303) for x in range(64,89)
                 if (lambda rgb:rgb[0]<80 and rgb[1]>80 and rgb[2]>100)(pixels[(y*width+x)*3:(y*width+x)*3+3]))>=12
         if native.launch_prerequisites(text,requests,expected) and row and match_body(width,height,pixels,text,view=expected) and match_overlay(width,height,pixels,text):return
        if time.monotonic()>deadline:raise TimeoutError(f'native app{expected} ready/assets/retained render')
        time.sleep(.2)
      def app_close(name,view):
       point(748,106);button(True);button(False)
       deadline=time.monotonic()+20;attempt=0
       while True:
        width,height,pixels=capture(f'{name}-{attempt}.ppm');attempt+=1
        text=(out/'serial.log').read_text(errors='replace');marker=f'derp-native closed view={view} result=Ok(())'
        if retired(text,view) and match_overlay(width,height,pixels,text.rsplit(marker,1)[1]):return
        if time.monotonic()>deadline:raise TimeoutError(f'app{view} async flush/renderer retirement/native close')
        time.sleep(.2)
      app_ready('app-ready',3);app_close('app-closed',3)
      # Continue real primary/browser input after collection; live roots must
      # survive, and a subsequent application must get a new engine identity.
      point(900,400);button(True);button(False)
      for down in (True,False):call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':'tab'}}}]})
      deadline=time.monotonic()+10
      while True:
       text=(out/'serial.log').read_text(errors='replace')
       if re.search(r'input-dispatch command=ViewKey .*window: Some.*key: Tab, state: Released.*result=Ok\(Completed\)',text):break
       if time.monotonic()>deadline:raise TimeoutError('primary native input did not survive retirement')
       time.sleep(.1)
      point(70,20);button(True);button(False)
      deadline=time.monotonic()+10;attempt=0
      while True:
       width,height,pixels=capture(f'after-close-popup-{attempt}.ppm');attempt+=1
       if match_overlay(width,height,pixels,(out/'serial.log').read_text(errors='replace'),popup=True):break
       if time.monotonic()>deadline:raise TimeoutError('shell interaction did not survive retirement')
       time.sleep(.2)
      point(180,310);button(True);button(False)
      app_ready('fresh-view',4);app_close('fresh-closed',4)
      call('quit');assert process.wait(timeout=10)==0
      (out/'result.txt').write_text('PASS ARM/KVM native app3 render/close, continued primary input and shell popup, fresh app4 render/close with normal GC/join/FIFO proof\n')
      return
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
     (out/'result.txt').write_text('PASS actual ARM/KVM populated retained browser + EffectWeb popup, physical title move and resize'+'\n')
   finally:
    if process.poll() is None:process.kill();process.wait()
    if fixture is not None:fixture.terminate();fixture.wait(timeout=5);fixture_log.close()
 print(f'PASS shell startup/launcher: {out}')
if __name__=='__main__':main()
