#!/usr/bin/env python3
"""Cold replay: real launcher, metadata-resolved text window and native close.

Reuses an authenticated recorded ARM image and its TLS certificate, not a mock
bridge. All actual frames/input/HTTP/serial data stay in the new ignored output.
"""
import hashlib,importlib.util,json,os,shlex,shutil,ssl,stat,subprocess,sys,tempfile,time
sys.dont_write_bytecode = True
from pathlib import Path
root=Path(__file__).resolve().parents[3]
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
mode=load('mode',root/'scripts/test-gpu-mode.py');oracle=load('oracle',root/'scripts/shell_oracle.py');native=load('native',root/'apps/derp/native_oracle.py');ppm=load('ppm',root/'scripts/test-display.py')
def text_row_rendered(frame):
 # The actual copied explorer uses FileText/text-cyan-500 for this fixture.
 # Body8x8 samples can match before asynchronous file rows mount; require the
 # rendered target icon before sending coordinates into that row.
 width,height,pixels=frame
 return sum(1 for y in range(282,303) for x in range(64,89)
            if (lambda rgb:rgb[0]<80 and rgb[1]>80 and rgb[2]>100)(pixels[(y*width+x)*3:(y*width+x)*3+3]))>=12
boot,out=map(lambda p:Path(p).resolve(),sys.argv[1:])
if os.uname().machine!='aarch64':raise ValueError('ARM runner required')
if not any(out.is_relative_to(root/name) for name in ('target','artifacts')):raise ValueError('ignored output required')
out.mkdir(parents=True,exist_ok=False)
https=out/'https';https.mkdir()
for name in ('ca.pem','server.pem','server.key','https-root.der','https-nonce'):
 shutil.copyfile(boot/'https'/name,https/name)
 if name.endswith('.key'):(https/name).chmod(0o600)
args=shlex.split((boot/'command.txt').read_text())
if args[0]=='cd':args=args[3:]
while '-qmp' in args:
 i=args.index('-qmp');del args[i:i+2]
args=[arg for arg in args if arg!='-S']
assert 'aarch64' in args[0] and args[args.index('-accel')+1]=='kvm'
# Preserve the authenticated image. Only its generated prelaunch clock scalar
# changes in an owned copy; refresh after compilation like xtask::run does.
fat_args=[(i,arg) for i,arg in enumerate(args) if 'file=fat:ro:' in arg]
assert len(fat_args)==1
fat_index,fat_argument=fat_args[0];original_fat=Path(fat_argument.split('file=fat:ro:',1)[1]);fat=out/'fat';fat.mkdir()
records={}
for line in (boot/'image.sha256').read_text().splitlines():
 digest,name=line.split(maxsplit=1);name=name.lstrip('*');relative=Path(name)
 if relative.is_absolute() or '..' in relative.parts:raise ValueError('image manifest escapes FAT')
 source=original_fat/relative
 if not stat.S_ISREG(source.lstat().st_mode) or source.is_symlink():raise ValueError('nonregular image input')
 if hashlib.sha256(source.read_bytes()).hexdigest()!=digest:raise ValueError(f'original image changed: {name}')
 destination=fat/relative;destination.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(source,destination);records[name]=digest
assert set(records)=={'kernel','limine.conf','launch-contract','EFI/BOOT/BOOTAA64.EFI','boot-time','https-root.der','https-nonce','browser-resources.tar'}
if (fat/'launch-contract').read_bytes()!=(root/'board/qemu-virt/browser-gpu-launch-contract.txt').read_bytes():raise ValueError('this replay admits only the recorded browser-gpu profile')
if any(arg.startswith(('wav,','virtio-sound-pci')) for arg in args):raise ValueError('audio output must use its own admitted replay harness')
now=int(time.time())
for name in ('server.pem','ca.pem'):
 certificate=ssl._ssl._test_decode_cert(str(https/name))
 if not ssl.cert_time_to_seconds(certificate['notBefore'])<=now<ssl.cert_time_to_seconds(certificate['notAfter']):raise ValueError('replay certificate expired/not yet valid')
if ssl.PEM_cert_to_DER_cert((https/'ca.pem').read_text())!=(fat/'https-root.der').read_bytes():raise ValueError('TLS root differs from guest image')
old=int.from_bytes((fat/'boot-time').read_bytes(),'little');(fat/'boot-time').write_bytes(now.to_bytes(8,'little'))
(out/'clock-provenance.json').write_text(json.dumps({'original':old,'prelaunch':now,'policy':'same fresh scalar as xtask; other bytes authenticated unchanged'},indent=2))
(out/'image.sha256').write_text(''.join(hashlib.sha256((fat/name).read_bytes()).hexdigest()+'  '+name+'\n' for name in records))
args[fat_index]=fat_argument.replace(str(original_fat),str(fat))
for i,arg in enumerate(args):
 if 'if=pflash' in arg and 'readonly=on' not in arg:
  source=arg.split('file=',1)[1];mode.fresh_arm_vars(boot,out/'VARS.fd');args[i]=arg.replace(source,str(out/'VARS.fd'))
result={'text_window':False,'native_close':False,'native_veto':False,'native_reopen':False,'media_acceptance':False};process=server=None;started=time.monotonic()
try:
 with (https/'requests.log').open('wb') as log:
  server=subprocess.Popen([sys.executable,str(root/'xtask/https_fixture.py'),'serve_browser',str(https)],cwd=root,env=dict(os.environ,ALUMINOS_DERP_ORIGIN='http://127.0.0.1:31983'),stdout=log,stderr=subprocess.STDOUT)
  deadline=time.monotonic()+10
  while not (https/'ready').exists():
   if server.poll() is not None:raise RuntimeError('owned HTTPS fixture failed to bind')
   if time.monotonic()>deadline:raise TimeoutError('HTTPS fixture readiness')
   time.sleep(.05)
  with tempfile.TemporaryDirectory(prefix='derp-interactions-') as sockets:
   socket=Path(sockets)/'qmp';args+=['-S','-qmp',f'unix:{socket},server=on,wait=off'];(out/'argv.json').write_text(json.dumps(args,indent=2))
   with (out/'serial.log').open('wb') as serial,(out/'stderr.log').open('wb') as error:
    process=subprocess.Popen(args,stdout=serial,stderr=error,cwd=out)
    with mode.connect(socket,process) as peer,(out/'qmp.jsonl').open('w') as transcript:
     reader=peer.makefile('rb')
     def receive():
      line=reader.readline()
      if not line:raise RuntimeError('QMP disconnected')
      value=json.loads(line);transcript.write(json.dumps(value)+'\n');transcript.flush();return value
     assert 'QMP' in receive()
     sequence=0
     def call(name,arguments=None):
      global sequence
      sequence+=1;identity=f'{name}-{sequence}';request={'execute':name,'arguments':arguments or {},'id':identity};transcript.write(json.dumps({'host-command':request})+'\n');transcript.flush();peer.sendall(json.dumps(request).encode()+b'\n')
      while True:
       value=receive()
       if value.get('id')==identity:
        if 'error' in value:raise RuntimeError(value)
        return value['return']
     def text():return (out/'serial.log').read_text(errors='replace')
     def requests():return (https/'requests.log').read_text() if (https/'requests.log').exists() else ''
     def capture(name):
      path=out/name;call('screendump',{'filename':str(path)});return ppm.parse(path.read_bytes())
     def wait(name,predicate,timeout=35):
      deadline=time.monotonic()+timeout;attempt=0
      while True:
       try:frame=capture(f'{name}-{attempt:03}.ppm')
       except ValueError as error:
        if name!='initial' or str(error)!='expected 1024x768 RGB8':raise
        frame=None # Preserve early UEFI mode captures; native mode is1024x768.
       attempt+=1
       if frame is not None and predicate(frame,text()):return frame
       if process.poll() is not None or 'TEST FAIL' in text():raise RuntimeError(f'{name}: guest failed')
       if time.monotonic()>deadline:raise TimeoutError(name)
       time.sleep(.2)
     def point(x,y):call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':round(x*32767/1023)}},{'type':'abs','data':{'axis':'y','value':round(y*32767/767)}}]})
     def click(x,y):
      point(x,y)
      for down in (True,False):call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
     def key(name):
      for down in (True,False):call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
     call('qmp_capabilities');call('cont')
     # Match scripts/test-shell.py: wait through firmware/native GPU handoff
     # before requesting scanout captures.
     deadline=time.monotonic()+60
     while 'shell-start status=0' not in text():
      if 'TEST FAIL' in text() or process.poll() is not None:raise RuntimeError('native startup failed')
      if time.monotonic()>deadline:raise TimeoutError('native startup before capture')
      time.sleep(.1)
     wait('initial',lambda frame,serial:'shell-start status=0' in serial and oracle.match_overlay(*frame,serial) and '"readyState":"complete"' in serial,timeout=60)
     click(85,20);wait('launcher',lambda frame,serial:oracle.match_overlay(*frame,serial,popup=True))
     click(180,310);wait('root3',lambda frame,serial:native.launch_prerequisites(serial,requests(),3) and oracle.match_body(*frame,serial,view=3) and text_row_rendered(frame))
     # The filename is a single-click open action. Do not also send Enter:
     # that independently opens another app and can exhaust stream admission.
     click(200,292)
     wait('text4',lambda frame,serial:native.ready_for_view(serial,4) and 'DERP GET /api/files/text?path=arm-notes.txt status=200' in requests() and oracle.match_body(*frame,serial,view=4) and native.text_content_rendered(*frame))
     result['text_window']=True
     # Embedded viewers hide their close button. Match the original Qt window
     # shortcut through physical keys and the app's typed close/flush bridge.
     for name,down in [('ctrl',True),('w',True),('w',False),('ctrl',False)]:
      call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
     # Proof hashes are cached across occlusion; a restored identical body need
     # not emit another log. Require actual close plus the current QMP pixels.
     wait('close4',lambda frame,serial:'derp-native closed view=4 result=Ok(())' in serial and oracle.match_body(*frame,serial,view=3))
     result['native_close']=True
     reopened_requests=len(requests())
     for name,down in [('ctrl',True),('shift',True),('t',True),('t',False),('shift',False),('ctrl',False)]:
      call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
     def reopened(frame,serial):
      identity=native.reopen_identity(serial,4)
      return (identity is not None and native.ready_for_view(serial,identity[1])
              and 'DERP GET /api/files/text?path=arm-notes.txt status=200' in requests()[reopened_requests:]
              and oracle.match_body(*frame,serial,view=identity[1]) and oracle.match_overlay(*frame,serial) and native.text_content_rendered(*frame))
     wait('reopened',reopened)
     app,view=native.reopen_identity(text(),4)
     result['native_reopen']=True;result['reopened_app']=app;result['reopened_view']=view
     for name,down in [('ctrl',True),('w',True),('w',False),('ctrl',False)]:
      call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
     wait('reclose',lambda frame,serial:f'derp-native closed view={view} result=Ok(())' in serial and oracle.match_body(*frame,serial,view=3))
     # A fresh popup over the surviving root proves shell input remains live.
     click(85,20);wait('continued-popup',lambda frame,serial:oracle.match_overlay(*frame,serial,popup=True))
     result['continued_shell_input']=True
     call('quit');assert process.wait(timeout=10)==0
except Exception as error:result['error']=str(error);raise
finally:
 if process and process.poll() is None:process.terminate();process.wait(timeout=10)
 if server and server.poll() is None:server.terminate();server.wait(timeout=10)
 result['elapsed_seconds']=round(time.monotonic()-started,3);(out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
 print(json.dumps(result,indent=2))
