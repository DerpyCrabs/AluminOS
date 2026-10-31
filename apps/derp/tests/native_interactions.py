#!/usr/bin/env python3
"""Cold replay: real launcher, metadata-resolved text window and native close.

Reuses an authenticated recorded target image and its TLS certificate, not a mock
bridge. All actual frames/input/HTTP/serial data stay in the new ignored output.
"""
import argparse,hashlib,importlib.util,json,os,re,shlex,shutil,ssl,stat,subprocess,sys,tempfile,time
sys.dont_write_bytecode = True
from pathlib import Path
root=Path(__file__).resolve().parents[3]
sys.path.insert(0,str(root/'apps/derp'))
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
platform=load('native_platform',root/'apps/derp/native_platform.py')
mode=load('mode',root/'scripts/test-gpu-mode.py');oracle=load('oracle',root/'scripts/shell_oracle.py');native=load('native',root/'apps/derp/native_oracle.py');scheduler=load('scheduler_oracle',root/'apps/derp/scheduler_oracle.py');ppm=load('ppm',root/'tests/desktop-ux/oracle.py')
def text_row_rendered(frame):
 # The actual copied explorer uses FileText/text-cyan-500 for this fixture.
 # Body8x8 samples can match before asynchronous file rows mount; require the
 # rendered target icon before sending coordinates into that row.
 width,height,pixels=frame
 return sum(1 for y in range(282,303) for x in range(64,89)
            if (lambda rgb:rgb[0]<80 and rgb[1]>80 and rgb[2]>100)(pixels[(y*width+x)*3:(y*width+x)*3+3]))>=12
parser=argparse.ArgumentParser()
parser.add_argument('boot',type=Path);parser.add_argument('output',type=Path)
parser.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64')
parser.add_argument('--origin',default='http://127.0.0.1:31983')
parser.add_argument('--workflow',choices=('text','clipboard','feed','scheduler','scheduler-four','edit','keys','image','veto'),default='text')
parser.add_argument('--library',type=Path)
parser.add_argument('--proxy-upstream',type=int)
parser.add_argument('--primary-content-probe',action='store_true')
parser.add_argument('--feed-close-mode',choices=('chrome','shortcut'),default='chrome')
parser.add_argument('--paste-mode',choices=('shortcut','toolbar'),default='shortcut')
a=parser.parse_args();boot=a.boot.resolve();out=a.output.resolve()
if a.workflow=='image':image_output=load('image_output',root/'apps/derp/image_oracle.py')
if a.workflow=='keys':key_trace=load('key_trace',root/'apps/derp/key_oracle.py')
if a.primary_content_probe:
 import urllib.request
 probe=(root/'apps/derp/tests/fixtures/primary-feed-probe.js').read_bytes()
 with urllib.request.urlopen(a.origin+'/desktop',timeout=3) as response:
  if probe not in response.read():raise ValueError('served primary-content probe differs from exact named fixture')
if a.workflow=='edit':
 if not a.library or not a.library.resolve().is_relative_to(root/'artifacts'):raise ValueError('owned ignored editable library required')
 if (a.library.resolve()/'arm-notes.txt').is_symlink():raise ValueError('editable fixture must be a regular owned file')
 if (a.library.resolve()/'arm-notes.txt').read_bytes()!=b'Derp ARM acceptance document\n':raise ValueError('fresh exact editable fixture required; preserve prior writes')
if a.workflow=='clipboard':
 import urllib.request
 with urllib.request.urlopen(a.origin+'/api/config',timeout=3) as response:
  if not native.clipboard_fixture_writable(json.loads(response.read())):raise ValueError('clipboard fixture must explicitly permit Source, CopyTarget and MoveTarget')
if a.workflow in ('clipboard','keys','veto'):
 if not a.library or not a.library.resolve().is_relative_to(root/'artifacts'):raise ValueError('owned ignored library required')
 library=a.library.resolve()
 if (library/'CopyTarget/Source').exists() or (library/'MoveTarget/Source').exists():raise ValueError('fresh owned clipboard library required; preserve prior run')
 if (library/'Source/payload.txt').read_bytes()!=b'Native clipboard ARM payload\n':raise ValueError('clipboard fixture differs')
if a.target=='aarch64' and os.uname().machine!='aarch64':raise ValueError('ARM KVM runner required')
if not any(out.is_relative_to(root/name) for name in ('target','artifacts')):raise ValueError('ignored output required')
out.mkdir(parents=True,exist_ok=False)
shutil.copyfile(Path(__file__),out/'executed-harness.py')
helpers=out/'executed-helpers';helpers.mkdir()
for helper in ('apps/derp/native_oracle.py','apps/derp/scheduler_oracle.py','apps/derp/key_oracle.py','apps/derp/image_oracle.py','apps/derp/native_platform.py','scripts/shell_oracle.py','tests/desktop-ux/oracle.py','scripts/test-gpu-mode.py','scripts/replay_firmware.py'):
 source=root/helper
 if not source.is_file():raise ValueError(f'missing executed helper: {helper}')
 shutil.copyfile(source,helpers/source.name)
https=out/'https';https.mkdir()
for name in ('ca.pem','server.pem','server.key','https-root.der','https-nonce'):
 shutil.copyfile(boot/'https'/name,https/name)
 if name.endswith('.key'):(https/name).chmod(0o600)
args=shlex.split((boot/'command.txt').read_text())
if args[0]=='cd':args=args[3:]
while '-qmp' in args:
 i=args.index('-qmp');del args[i:i+2]
args=[arg for arg in args if arg!='-S']
platform.validate_replay(a.target,args)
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
assert set(records)=={'kernel','limine.conf','launch-contract','EFI/BOOT/'+platform.efi(a.target),'boot-time','https-root.der','https-nonce','browser-resources.tar'}
if (fat/'launch-contract').read_bytes()!=(root/'board'/platform.board(a.target)/'browser-gpu-launch-contract.txt').read_bytes():raise ValueError('this replay admits only the recorded browser-gpu profile')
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
  source=arg.split('file=',1)[1];platform.fresh_vars(boot,out/'VARS.fd',a.target);args[i]=arg.replace(source,str(out/'VARS.fd'))
display_extent=None
result={'target':a.target,'clipboard_copy':False,'clipboard_move':False,'clipboard_cleared':False,'text_window':False,'native_close':False,'native_veto':False,'native_reopen':False,'media_acceptance':False};process=server=proxy=None;started=time.monotonic()
try:
 if a.workflow=='veto':
  origin=re.fullmatch(r'http://127\.0\.0\.1:(\d+)',a.origin)
  if not origin or not a.proxy_upstream:raise ValueError('owned loopback proxy/upstream required')
  with (out/'transfer-proxy.log').open('wb') as log:
   proxy=subprocess.Popen([sys.executable,str(root/'apps/derp/tests/transfer_gate.py'),str(out/'transfer-gate'),'--port',origin[1],'--upstream',str(a.proxy_upstream)],cwd=root,stdout=log,stderr=subprocess.STDOUT)
  deadline=time.monotonic()+5
  while not (out/'transfer-gate/ready').exists():
   if proxy.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned transfer gate startup failed')
   time.sleep(.02)
 with (https/'requests.log').open('wb') as log:
  server=subprocess.Popen([sys.executable,str(root/'xtask/https_fixture.py'),'serve_browser',str(https)],cwd=root,env=dict(os.environ,ALUMINOS_DERP_ORIGIN=a.origin),stdout=log,stderr=subprocess.STDOUT)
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
      global display_extent
      path=out/name;call('screendump',{'filename':str(path)});frame=ppm.parse_ppm(path.read_bytes())
      if platform.display_ready(frame[0],frame[1],text()):display_extent=frame[:2]
      return frame
     def wait(name,predicate,timeout=35):
      deadline=time.monotonic()+timeout;attempt=0
      while True:
       frame=capture(f'{name}-{attempt:03}.ppm')
       attempt+=1
       if frame is not None and predicate(frame,text()):return frame
       if process.poll() is not None or 'TEST FAIL' in text():raise RuntimeError(f'{name}: guest failed')
       if time.monotonic()>deadline:raise TimeoutError(name)
       time.sleep(.2)
     def point(x,y):
      if display_extent is None or not platform.display_ready(*display_extent,text()):raise ValueError('physical input requires current native scanout/viewport')
      px,py=platform.pointer(x,y,*display_extent)
      call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':px}},{'type':'abs','data':{'axis':'y','value':py}}]})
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
     wait('initial',lambda frame,serial:platform.display_ready(frame[0],frame[1],serial) and 'shell-start status=0' in serial and oracle.match_overlay(*frame,serial) and platform.initial_document_ready(a.target,serial,requests()) and (a.target=='aarch64' or native.primary_content_rendered(*frame)),timeout=60)
     primary_region=native.body_region_bounds(next(regions for identity,_,_,_,regions in oracle.proofs(text()) if identity==1))
     click(85,20);wait('launcher',lambda frame,serial:oracle.match_overlay(*frame,serial,popup=True))
     click(180,310);wait('root3',lambda frame,serial:native.launch_prerequisites(serial,requests(),3) and native.library_rows_rendered(*frame,requests()) and (a.workflow=='scheduler-four' or oracle.match_body(*frame,serial,view=3)) and (a.workflow not in ('text','scheduler','edit') or text_row_rendered(frame)))
     if a.workflow=='feed':
      result['four_usable_apps']=False;result['primary_request_progress']=False;result['leader_handoff']=False
      def key_window():
       after=len(text());key('shift');deadline=time.monotonic()+5
       while True:
        found=re.search(r'ViewKey \{ window: Some\(WindowId\(NodeId\((\d+)\)\)\), key: LeftShift, state: Released, modifiers: 0',text()[after:])
        if found:return int(found[1])
        if time.monotonic()>deadline:raise TimeoutError('native key focus observation')
        time.sleep(.01)
      def child_file(frame):
       w,h,pixels=frame
       return sum(1 for y in range(206,232) for x in range(64,89) if (lambda rgb:rgb[0]<80 and rgb[1]>80 and rgb[2]>100)(pixels[(y*w+x)*3:(y*w+x)*3+3]))>=12
      def listed(frame):
       w,h,pixels=frame
       return len({pixels[(y*w+x)*3:(y*w+x)*3+3] for y in range(165,355) for x in range(100,330)})>8
      windows={};observations=[]
      for view in (3,4,5,6):
       if view!=3:
        click(85,20);wait(f'feed-popup{view}',lambda frame,serial:oracle.match_overlay(*frame,serial,popup=True));click(180,310)
       wait(f'feed-root{view}',lambda frame,serial:native.ready_for_view(serial,view) and native.library_rows_rendered(*frame,requests()) and oracle.match_body(*frame,serial,view=view) and oracle.match_overlay(*frame,serial) and listed(frame))
       windows[view]=key_window()
       after_requests=len(requests());click(200,330)
       wait(f'feed-source{view}',lambda frame,serial:'DERP GET /api/files?virtual_browser=true&dir=Source&offset=0 status=200' in requests()[after_requests:] and oracle.match_body(*frame,serial,view=view) and child_file(frame))
       observations.append({'view':view,'input_window':windows[view],'ordinary_request':True,'rendered_file_icon':True})
      assert len(set(windows.values()))==4,'native window identities collided'
      result['app_progress']=observations
      sources=native.shared_feed_sources(text(),requests())
      assert sources is not None,'app source sharing not qualified independently of primary SSE'
      result['shared_sources']=sources
      assert 'https start error=Capacity' not in text()
      assert len(re.findall(r'derp-feed delivery view=\d+ channel=\d+ epoch=\d+ kind=0',text()))==1
      result['four_usable_apps']=True;result['app_progress']=observations
      def focus_panel(window):
       # A task click is only admission. Wait native engine focus completion
       # BEFORE any content pointer/key; a guessed delay can undo the task raise.
       if scheduler.focused_window(text())==window:return
       for x in [250,410,570,730,880]+list(range(210,950,30)):
        click(x,20);deadline=time.monotonic()+.5
        while time.monotonic()<deadline:
         if scheduler.focused_window(text())==window:return
         time.sleep(.01)
       raise TimeoutError('native task focus ACK target')
      # The browser is the only remaining native window, distinct from all four
      # app IDs. Shell overlay focus is None and cannot satisfy this condition.
      click(250,20);deadline=time.monotonic()+5
      while True:
       primary_window=scheduler.focused_window(text())
       if primary_window is not None and primary_window not in windows.values():break
       if time.monotonic()>deadline:raise TimeoutError('primary task native focus ACK')
       time.sleep(.01)
      point(200,400);assert key_window()==primary_window,'primary input identity differs'
      before=len(requests());px,py,pw,ph=primary_region
      if a.primary_content_probe:
       probe_x,probe_y=px+pw-130,py+ph-64
       after=len(text());point(probe_x,probe_y);deadline=time.monotonic()+5
       while f'ViewPointer {{ window: Some(WindowId(NodeId({primary_window}))), kind: 2,' not in text()[after:]:
        if time.monotonic()>deadline:raise TimeoutError('primary probe native hit-test authority')
        time.sleep(.01)
       click(probe_x,probe_y)
       def primary_done(frame,serial):
        w,h,pixels=frame;left=px+pw-236;top=py+ph-84
        green=sum(pixels[(y*w+x)*3:(y*w+x)*3+3]==b'\x00\x99\x66' for y in range(top,top+12) for x in range(left,left+12))
        return (green==144 and 'DERP GET /api/files?virtual_browser=true&dir=CopyTarget&offset=0&broker_primary_probe=1 status=200' in requests()[before:]
                and oracle.match_body(*frame,serial,view=1) and oracle.match_overlay(*frame,serial))
       wait('feed-primary-content',primary_done)
      else:
       click(px+pw-66,py-18)
       wait('feed-primary-reload',lambda frame,serial:re.search(r'GET /desktop status=200',requests()[before:]) is not None and oracle.match_overlay(*frame,serial))
      result['primary_request_progress']=True;result['primary_input_window']=primary_window
      focus_panel(windows[3]);before=len(text());before_streams=requests().count('DERP GET /api/events/stream status=200')
      result['leader_close_input']=a.feed_close_mode
      if a.feed_close_mode=='chrome':
       ax,ay,aw,ah=native.body_region_bounds(next(regions for identity,_,_,_,regions in oracle.proofs(text()) if identity==3))
       click(ax+aw-20,ay-18)
      else:
       for name,down in [('ctrl',True),('w',True),('w',False),('ctrl',False)]:
        call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
      wait('feed-leader-closed',lambda frame,serial:'derp-native closed view=3 result=Ok(())' in serial[before:])
      wait('feed-new-leader',lambda frame,serial:re.search(r'derp-feed delivery view=(4|5|6) channel=\d+ epoch=\d+ kind=0',serial) is not None and requests().count('DERP GET /api/events/stream status=200')==before_streams+1)
      handoff=native.feed_handoff(text(),3,sources['producer_lease'],sources['app_cpp'],sources['primary_cpp'])
      assert handoff is not None,'source handoff preceded real finish/retirement/FIFO or primary stream was lost'
      result['leader_handoff']=True;result['leader_retired']=True;result['handoff']=handoff
      # The survivor must still issue and render an ordinary directory operation
      # after the new source starts; old Source pixels alone cannot establish it.
      new_leader=handoff['view'];focus_panel(windows[new_leader])
      wait('feed-survivor',lambda frame,serial:oracle.match_body(*frame,serial,view=new_leader) and child_file(frame))
      before=len(requests());click(200,177)
      wait('feed-survivor-root',lambda frame,serial:'DERP GET /api/files?virtual_browser=true&dir=&offset=0 status=200' in requests()[before:] and listed(frame) and oracle.match_body(*frame,serial,view=new_leader))
      before=len(requests());click(200,244)
      wait('feed-survivor-copytarget',lambda frame,serial:'DERP GET /api/files?virtual_browser=true&dir=CopyTarget&offset=0 status=200' in requests()[before:] and child_file(frame) and oracle.match_body(*frame,serial,view=new_leader))
      result['surviving_leader']=new_leader;result['post_handoff_progress']=True
     elif a.workflow=='scheduler-four':
      # Diagnostic admission is deliberately NOT ready/render acceptance.
      result['diagnostic_only']=True;result['four_usable_apps']=False
      for view in (4,5,6):
       click(85,20);wait(f'scheduler-popup{view}',lambda frame,serial:oracle.match_overlay(*frame,serial,popup=True));click(180,310)
       wait(f'scheduler-admitted{view}',lambda frame,serial:native.ready_for_view(serial,view) and oracle.match_overlay(*frame,serial))
      until=time.monotonic()+8
      while time.monotonic()<until:
       frame=capture(f'scheduler-four-settle-{sequence:06}.ppm');time.sleep(.2)
      result['diagnostic_row_icon_before_snapshot']=text_row_rendered(frame)
      result['diagnostic_body_matches_before_snapshot']=oracle.match_body(*frame,text(),view=6)
      bounds=native.body_region_bounds(next(r for v,_,_,_,r in oracle.proofs(text()) if v==6))
      ax,ay,aw,ah=bounds;before=len(text());click(ax+aw-20,ay-18)
      wait('scheduler-snapshot6',lambda frame,serial:'Derp close callback rejected for view 6: DERP-SCHED-SNAPSHOT' in serial[before:],timeout=5)
      traces=scheduler.snapshots(text());assert any(trace['view']==6 for trace in traces),'missing/overflowed diagnostic trace'
      (out/'scheduler-traces.json').write_text(json.dumps(traces,indent=2)+'\n')
      result['scheduler_snapshot']=True
      assert 'Shell retirement cancel view=6' not in text() and 'derp-native closed view=6' not in text(),'diagnostic veto failed'
     elif a.workflow=='scheduler':
      # Diagnostic only: finite host dwell, no guest timer or rendering mutation.
      # The existing DesktopPage close callback snapshots before throwing
      # through the real synchronous-veto path. It intentionally skips flush.
      result['diagnostic_only']=True;result['scheduler_snapshot']=False
      root_focus=scheduler.focused_window(text());assert root_focus is not None,'missing native app focus ACK'
      root_bounds=native.body_region_bounds(next(r for v,_,_,_,r in oracle.proofs(text()) if v==3))
      click(200,292)
      wait('scheduler-text-delivered',lambda frame,serial:native.ready_for_view(serial,4) and 'DERP GET /api/files/text?path=arm-notes.txt status=200' in requests())
      until=time.monotonic()+8
      while time.monotonic()<until:
       frame=capture(f'scheduler-settle-{sequence:06}.ppm');time.sleep(.2)
      result['text_glyph_before_snapshot']=native.text_content_rendered(*frame)
      bounds=native.body_region_bounds(next(r for v,_,_,_,r in oracle.proofs(text()) if v==4))
      ax,ay,aw,ah=bounds;before=len(text());click(ax+aw-20,ay-18)
      wait('scheduler-snapshot4',lambda frame,serial:'DERP-SCHED-SNAPSHOT' in serial[before:],timeout=5)
      snapshots=[line for line in text().splitlines() if 'DERP-SCHED-SNAPSHOT' in line]
      (out/'scheduler-snapshots.log').write_text('\n'.join(snapshots)+'\n')
      assert 'derp-native closed view=4' not in text() and 'Shell retirement cancel view=4' not in text(),'diagnostic veto failed'
      result['scheduler_snapshot']=True;result['diagnostic_veto4']=True
      # Now veto the actual producer through the same real title-X path. Its
      # source/lease must stay live; this is a diagnostic throw, not save parity.
      click(410,20);deadline=time.monotonic()+5
      while scheduler.focused_window(text())!=root_focus:
       if time.monotonic()>deadline:raise TimeoutError('diagnostic root native focus ACK')
       time.sleep(.01)
      point(200,330)
      ax,ay,aw,ah=root_bounds;before=len(text());click(ax+aw-20,ay-18)
      wait('scheduler-veto3',lambda frame,serial:'Derp close callback rejected for view 3' in serial[before:] and 'DERP-SCHED-SNAPSHOT' in serial[before:] and oracle.match_body(*frame,serial,view=3))
      assert 'Shell retirement cancel view=3' not in text() and 'derp-native closed view=3' not in text()
      starts=re.findall(r'derp-feed delivery view=(\d+) channel=(\d+) epoch=(\d+) kind=0',text())
      assert len(starts)==1 and starts[0][0]=='3','producer lease changed after diagnostic veto'
      result['diagnostic_leader_veto']=True
      lease=scheduler.live_diagnostic_veto(text());assert lease,'missing live lease/transport veto proof'
      result['diagnostic_live_lease']=lease
      traces=scheduler.snapshots(text());assert {trace['view'] for trace in traces}=={3,4},'missing/overflowed diagnostic trace'
      (out/'scheduler-traces.json').write_text(json.dumps(traces,indent=2)+'\n')
      (out/'scheduler-snapshots.log').write_text('\n'.join(line for line in text().splitlines() if 'DERP-SCHED-SNAPSHOT' in line)+'\n')
     elif a.workflow=='veto':
      result['async_transfer_veto']=False;result['leader_veto_lease']=False
      library=a.library.resolve();payload=b'Native clipboard ARM payload\n';gate=out/'transfer-gate'
      def chord(*names):
       for down,keys in ((True,names),(False,reversed(names))):
        for name in keys:call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
      def await_log(after,needle,timeout=5):
       deadline=time.monotonic()+timeout
       while needle not in text()[after:]:
        if time.monotonic()>deadline:raise TimeoutError('native acknowledgement '+needle)
        time.sleep(.01)
      after=len(text()) # Select Source with native Ctrl held through mouse release.
      call('input-send-event',{'events':[{'type':'key','data':{'down':True,'key':{'type':'qcode','data':'ctrl'}}}]})
      await_log(after,'key: LeftControl, state: Pressed, modifiers: 4')
      after=len(text());click(200,340);await_log(after,'modifiers: 2, dx: 0, dy: 0 } result=Ok(Completed)')
      after=len(text());call('input-send-event',{'events':[{'type':'key','data':{'down':False,'key':{'type':'qcode','data':'ctrl'}}}]})
      await_log(after,'key: LeftControl, state: Released, modifiers: 0')
      chord('ctrl','x')
      wait('veto-cut',lambda frame,serial:'derp-native clipboard-set view=3 count=1 cut=true accepted=true' in serial and oracle.match_body(*frame,serial,view=3))
      source_window=scheduler.focused_window(text());assert source_window is not None
      starts=re.findall(r'derp-feed delivery view=(\d+) channel=(\d+) epoch=(\d+) kind=0',text());assert len(starts)==1 and starts[0][0]=='3'
      original_lease=int(starts[0][2])
      streams=re.findall(r'https-admission cpp=(\d+) path=/api/events/stream accepted-before=\d+',text());assert len(streams)==2
      primary_cpp,old_cpp=map(int,streams)
      click(85,20);wait('veto-launcher4',lambda frame,serial:oracle.match_overlay(*frame,serial,popup=True));click(180,310)
      wait('veto-library4',lambda frame,serial:native.ready_for_view(serial,4) and oracle.match_body(*frame,serial,view=4) and oracle.match_overlay(*frame,serial))
      click(410,20);deadline=time.monotonic()+5
      while scheduler.focused_window(text())!=source_window:
       if time.monotonic()>deadline:raise TimeoutError('veto source native focus ACK')
       time.sleep(.01)
      after=len(text());key('esc') # Clear JS file selection; preserve the native cut clipboard.
      await_log(after,'key: Escape, state: Released, modifiers: 0')
      click(200,244)
      wait('veto-copytarget',lambda frame,serial:'DERP GET /api/files?virtual_browser=true&dir=CopyTarget&offset=0 status=200' in requests() and oracle.match_body(*frame,serial,view=3))
      click(646,141) # The unchanged toolbar helper registers the real pending transfer flush.
      deadline=time.monotonic()+10
      while not (gate/'held.json').exists():
       if time.monotonic()>deadline:raise TimeoutError('actual job response held')
       time.sleep(.01)
      assert 'derp-native clipboard-read view=3 generation=1 count=1 cut=true' in text()
      capture('veto-held.ppm');before=len(text())
      regions=native.body_region_bounds(next(r for v,_,_,_,r in oracle.proofs(text()) if v==3));ax,ay,aw,ah=regions
      click(ax+aw-20,ay-18)
      deadline=time.monotonic()+5
      while not (begin:=re.search(r'derp-native close-begin view=3 token=(\d+) status=0',text()[before:])):
       if time.monotonic()>deadline:raise TimeoutError('actual native Closing admission')
       time.sleep(.01)
      token=int(begin[1]);assert token>0
      capture('veto-closing-held.ppm')
      assert 'Shell retirement cancel view=3' not in text(),'producer stopped before flush resolved'
      assert not (gate/'timed-out').exists() and not (gate/'overflow').exists()
      (out/'veto-release-observation.json').write_text(json.dumps({'token':token,'serial_bytes':len(text()),'held':json.loads((gate/'held.json').read_text()),'host_ns':time.monotonic_ns()},indent=2)+'\n')
      (gate/'release').write_text('native Closing admitted, release genuine job body\n')
      wait('veto-failed-live',lambda frame,serial:f'derp-native close-finish view=3 token={token} ready=false status=0' in serial and 'derp-native clipboard-complete view=3 generation=1 success=false accepted=true' in serial and oracle.match_body(*frame,serial,view=3) and oracle.match_overlay(*frame,serial))
      assert (library/'Source/payload.txt').read_bytes()==payload and not (library/'CopyTarget/Source').exists()
      assert 'Shell retirement cancel view=3' not in text() and 'derp-native closed view=3' not in text()
      assert len(re.findall(r'derp-feed delivery view=\d+ channel=\d+ epoch=\d+ kind=0',text()))==1
      assert not re.search(r'derp-feed delivery view=3 channel=\d+ epoch=\d+ kind=1',text())
      result['async_transfer_veto']=True;result['leader_veto_lease']=True;result['veto_token']=token
      before=len(requests());click(180,141)
      wait('veto-retry-home',lambda frame,serial:'DERP GET /api/files?virtual_browser=true&dir=&offset=0 status=200' in requests()[before:] and oracle.match_body(*frame,serial,view=3))
      click(200,292)
      wait('veto-retry-target',lambda frame,serial:'DERP GET /api/files?virtual_browser=true&dir=MoveTarget&offset=0 status=200' in requests() and oracle.match_body(*frame,serial,view=3))
      before=len(text());click(646,141)
      wait('veto-retried',lambda frame,serial:'derp-native clipboard-read view=3 generation=1 count=1 cut=true' in serial[before:] and 'derp-native clipboard-complete view=3 generation=1 success=true accepted=true' in serial and (library/'MoveTarget/Source/payload.txt').exists() and (library/'MoveTarget/Source/payload.txt').read_bytes()==payload and not (library/'Source').exists() and oracle.match_body(*frame,serial,view=3))
      result['veto_retry_same_generation']=True
      click(ax+aw-20,ay-18)
      wait('veto-close-handoff',lambda frame,serial:native.feed_handoff(serial,3,original_lease,old_cpp,primary_cpp) and oracle.match_body(*frame,serial,view=4) and oracle.match_overlay(*frame,serial))
      result['veto_close_handoff']=native.feed_handoff(text(),3,original_lease,old_cpp,primary_cpp)
      before=len(requests());click(200,292)
      wait('veto-survivor-progress',lambda frame,serial:'DERP GET /api/files?virtual_browser=true&dir=MoveTarget&offset=0 status=200' in requests()[before:] and native.source_folder_rendered(*frame) and oracle.match_body(*frame,serial,view=4) and oracle.match_overlay(*frame,serial))
      result['veto_surviving_app_progress']=True
     elif a.workflow=='image':
      result['image_rendered']=False;result['image_rotated']=False;result['image_original_size']=False
      click(200,244)
      wait('image4',lambda frame,serial:native.ready_for_view(serial,4) and 'DERP POST /api/desktop/resolve status=200' in requests() and image_output.quadrants(*frame,native.body_region_bounds(next(r for v,_,_,_,r in oracle.proofs(serial) if v==4))) and oracle.match_body(*frame,serial,view=4) and oracle.match_overlay(*frame,serial))
      result['image_rendered']=True
      region=native.body_region_bounds(next(r for v,_,_,_,r in oracle.proofs(text()) if v==4))
      key('r')
      wait('image-rotated',lambda frame,serial:image_output.quadrants(*frame,region,90) and oracle.match_body(*frame,serial,view=4) and oracle.match_overlay(*frame,serial))
      result['image_rotated']=True
      key('0');key('1')
      def original_image(frame,serial):
       proof=image_output.quadrants(*frame,region)
       return proof and abs(proof['bounds'][2]-proof['bounds'][0]-320)<=2 and abs(proof['bounds'][3]-proof['bounds'][1]-180)<=2 and 'DERP GET /api/media/arm-colors.png status=200' in requests() and oracle.match_body(*frame,serial,view=4) and oracle.match_overlay(*frame,serial)
      wait('image-original',original_image);result['image_original_size']=True
      for down,names in ((True,('ctrl','w')),(False,('w','ctrl'))):
       for name in names:call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
      wait('image-close',lambda frame,serial:'derp-native closed view=4 result=Ok(())' in serial and oracle.match_body(*frame,serial,view=3) and oracle.match_overlay(*frame,serial))
      result['image_close']=True
      before=len(requests())
      for down,names in ((True,('ctrl','shift','t')),(False,('t','shift','ctrl'))):
       for name in names:call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
      def reopened_image(frame,serial):
       identity=native.reopen_identity(serial,4)
       if not identity or not native.ready_for_view(serial,identity[1]):return False
       regions=next((r for v,_,_,_,r in oracle.proofs(serial) if v==identity[1]),None)
       return regions and image_output.quadrants(*frame,native.body_region_bounds(regions)) and oracle.match_body(*frame,serial,view=identity[1]) and oracle.match_overlay(*frame,serial)
      wait('image-reopened',reopened_image)
      app,view=native.reopen_identity(text(),4);result['image_reopened_app']=app;result['image_reopened_view']=view
      assert 'arm-colors.png' in requests()[before:],'reopen made no image HTTP progress'
      for down,names in ((True,('ctrl','w')),(False,('w','ctrl'))):
       for name in names:call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
      wait('image-reclosed',lambda frame,serial:f'derp-native closed view={view} result=Ok(())' in serial and oracle.match_body(*frame,serial,view=3) and oracle.match_overlay(*frame,serial))
      result['image_reopen']=True
      click(85,20);wait('image-live-popup',lambda frame,serial:oracle.match_overlay(*frame,serial,popup=True))
      result['image_continued_shell_input']=True
     elif a.workflow=='edit':
      result['editable_saved']=False
      library=a.library.resolve();file=library/'arm-notes.txt'
      original=file.read_bytes();expected=original+b'arm native save 53\n'
      def chord(*keys):
       for down,names in ((True,keys),(False,reversed(keys))):
        for name in names:call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
      click(200,292)
      wait('editable-delivered',lambda frame,serial:native.ready_for_view(serial,4) and 'DERP GET /api/files/text?path=arm-notes.txt status=200' in requests() and oracle.match_body(*frame,serial,view=4) and native.text_content_rendered(*frame),timeout=70)
      # Finite host settle is diagnostic only; actual acceptance below requires
      # physical editor input, native owner routing and exact real host bytes.
      time.sleep(3);capture('editable-before.ppm');click(180,184);chord('ctrl','end')
      for char in 'arm native save 53':key('spc' if char==' ' else char)
      key('ret');capture('editable-typed.ppm');chord('ctrl','s')
      wait('editable-saved',lambda frame,serial:file.read_bytes()==expected and 'DERP POST /api/files/edit status=200' in requests() and oracle.match_body(*frame,serial,view=4) and oracle.match_overlay(*frame,serial))
      result['editable_saved']=True;result['edited_sha256']=hashlib.sha256(expected).hexdigest()
      (out/'edited-document.txt').write_bytes(file.read_bytes())
     elif a.workflow=='text':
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
     else:
      def press(name,down):
       call('input-send-event',{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':name}}}]})
      def combo(*names):
       for name in names:press(name,True)
       for name in reversed(names):press(name,False)
      def consumed(after,needle):
       deadline=time.monotonic()+5
       while needle not in text()[after:]:
        if time.monotonic()>deadline:raise TimeoutError('input acknowledgement '+needle)
        time.sleep(.01)
      def paste():
       if a.paste_mode=='toolbar':click(646,141)
       else:combo('ctrl','v')
      result['paste_input_mode']=a.paste_mode
      def select(x,y):
       # Keyboard and tablet have independent virtqueues. Hold Ctrl until the
       # guest has consumed the pointer release, not merely its QMP enqueue.
       after=len(text());press('ctrl',True)
       consumed(after,'key: LeftControl, state: Pressed, modifiers: 4')
       after=len(text());click(x,y)
       consumed(after,'kind: 1,')
       consumed(after,'modifiers: 2, dx: 0, dy: 0 } result=Ok(Completed)') # Browser Ctrl=2; system key Ctrl=4.
       after=len(text());press('ctrl',False)
       consumed(after,'key: LeftControl, state: Released, modifiers: 0')
      def focus_window(window):
       deadline=time.monotonic()+5
       while scheduler.focused_window(text())!=window:
        if time.monotonic()>deadline:raise TimeoutError('native focus completion before content pointer')
        time.sleep(.01)
       after=len(text());point(200,330)
       consumed(after,f'ViewPointer {{ window: Some(WindowId(NodeId({window}))), kind: 2,')
      def listed(frame):
       width,height,pixels=frame
       return len({pixels[(y*width+x)*3:(y*width+x)*3+3] for y in range(165,355) for x in range(100,330)})>8
      library=a.library.resolve();payload=b'Native clipboard ARM payload\n'
      expected=hashlib.sha256(payload).hexdigest()
      wait('library3',lambda frame,serial:listed(frame) and oracle.match_body(*frame,serial,view=3))
      # Directories are ordered CopyTarget, MoveTarget, Source in the actual list.
      select(200,340);combo('ctrl','c')
      wait('copied-selection',lambda frame,serial:'derp-native clipboard-set view=3 count=1 cut=false accepted=true' in serial and oracle.match_body(*frame,serial,view=3))
      window3=int(re.search(r'ViewKey \{ window: Some\(WindowId\(NodeId\((\d+)\)\)\), key: LeftControl, state: Pressed, modifiers: 4',text())[1])
      result['input_window3']=window3
      click(85,20);wait('new-window-popup',lambda frame,serial:oracle.match_overlay(*frame,serial,popup=True));click(180,310)
      wait('library4',lambda frame,serial:native.ready_for_view(serial,4) and native.library_rows_rendered(*frame,requests()) and listed(frame) and oracle.match_body(*frame,serial,view=4))
      click(200,244)
      wait('copy-target',lambda frame,serial:'dir=CopyTarget&offset=0 status=200' in requests() and listed(frame) and oracle.match_body(*frame,serial,view=4))
      destination_window=scheduler.focused_window(text()) if a.workflow=='keys' else None
      paste()
      if a.workflow=='keys':
       result['diagnostic_only']=True
       time.sleep(3);capture('key-destination-before.ppm')
       result['actual_copy_completed_before_snapshot']=(library/'CopyTarget/Source/payload.txt').exists()
       bounds=native.body_region_bounds(next(regions for identity,_,_,_,regions in oracle.proofs(text()) if identity==4))
       ax,ay,aw,ah=bounds;before=len(text());click(ax+aw-20,ay-18)
       wait('key-snapshot4',lambda frame,serial:'Derp close callback rejected for view 4: DERP-KEY-SNAPSHOT' in serial[before:],timeout=5)
       click(410,20);deadline=time.monotonic()+5
       while scheduler.focused_window(text())!=window3:
        if time.monotonic()>deadline:raise TimeoutError('source Window focus ACK')
        time.sleep(.01)
       point(200,330)
       bounds=native.body_region_bounds(next(regions for identity,_,_,_,regions in oracle.proofs(text()) if identity==3))
       ax,ay,aw,ah=bounds;before=len(text());click(ax+aw-20,ay-18)
       wait('key-snapshot3',lambda frame,serial:'Derp close callback rejected for view 3: DERP-KEY-SNAPSHOT' in serial[before:],timeout=5)
       traces=key_trace.snapshots(text());assert {record['view'] for record in traces}=={3,4},'missing/truncated key snapshot'
       (out/'key-traces.json').write_text(json.dumps(traces,indent=2)+'\n')
       assert 'Shell retirement cancel view=3' not in text() and 'Shell retirement cancel view=4' not in text(),'diagnostic veto did not preserve views'
       destination=next(record for record in traces if record['view']==4)
       result['key_snapshots']=True;result['destination_owner_window']=destination_window
       result['window_ctrl_v_observed']=any(row[0].lower()=='v' and row[1] for row in destination['rows'])
       result['destination_active_element']=destination['active']
       adopted=re.search(r'Shell input adopted view=4 token=(\d+) key=86 label=118 down=1',text());assert adopted,'native V notadopted'
       assert f'Shell input completed view=4 token={adopted[1]} status=0' in text(),'native V notcompleted'
      else:
       copied=library/'CopyTarget/Source/payload.txt'
       wait('copied',lambda frame,serial:copied.exists() and hashlib.sha256(copied.read_bytes()).hexdigest()==expected and 'derp-native clipboard-complete view=4 generation=1 success=true accepted=true' in serial and 'DERP POST /api/file-jobs status=200' in requests() and listed(frame) and oracle.match_body(*frame,serial,view=4))
       result['clipboard_copy']=True
       if a.paste_mode=='shortcut':key('esc') # Original file-tools shortcut opens its operations dialog.
       wait('copied-listing',lambda frame,serial:native.source_folder_rendered(*frame) and oracle.match_body(*frame,serial,view=4) and oracle.match_overlay(*frame,serial))
       # Cut the copied directory in window4; paste it into window3's MoveTarget.
       select(200,217);combo('ctrl','x')
       wait('cut-selection',lambda frame,serial:'derp-native clipboard-set view=4 count=1 cut=true accepted=true' in serial and oracle.match_body(*frame,serial,view=4))
       click(410,20)
       focus_window(window3)
       wait('focus-root3',lambda frame,serial:oracle.match_body(*frame,serial,view=3) and oracle.match_overlay(*frame,serial))
       after=len(text());key('esc');consumed(after,f'ViewKey {{ window: Some(WindowId(NodeId({window3}))), key: Escape, state: Released, modifiers: 0')
       click(200,292)
       wait('move-target',lambda frame,serial:'dir=MoveTarget&offset=0 status=200' in requests() and listed(frame) and oracle.match_body(*frame,serial,view=3))
       paste();moved=library/'MoveTarget/Source/payload.txt'
       wait('moved',lambda frame,serial:moved.exists() and hashlib.sha256(moved.read_bytes()).hexdigest()==expected and 'derp-native clipboard-complete view=3 generation=2 success=true accepted=true' in serial and not copied.exists() and requests().count('DERP POST /api/file-jobs status=200')==2 and listed(frame) and oracle.match_body(*frame,serial,view=3))
       result['clipboard_move']=True;result['payload_sha256']=expected
       if a.paste_mode=='shortcut':key('esc')
       wait('moved-listing',lambda frame,serial:native.source_folder_rendered(*frame) and oracle.match_body(*frame,serial,view=3) and oracle.match_overlay(*frame,serial))
       # Await completed job polling/refresh, then another paste must be a no-op.
       wait('settled',lambda frame,serial:requests().count('DERP GET /api/file-jobs/')>=2 and oracle.match_body(*frame,serial,view=3))
       time.sleep(.5);before=requests().count('DERP POST /api/file-jobs status=');paste()
       until=time.monotonic()+2
       while time.monotonic()<until:
        assert requests().count('DERP POST /api/file-jobs status=')==before,'cut selection was not cleared'
        capture(f'empty-paste-{sequence:06}.ppm');time.sleep(.1)
       assert 'https start error=Capacity' not in text(),'guest transport capacity failure'
       result['clipboard_cleared']=True
       assert (library/'Source/payload.txt').read_bytes()==payload,'copy modified original payload'
     call('quit');assert process.wait(timeout=10)==0
except Exception as error:result['error']=f'{type(error).__name__}: {error}';raise
finally:
 if process and process.poll() is None:process.terminate();process.wait(timeout=10)
 if server and server.poll() is None:server.terminate();server.wait(timeout=10)
 if proxy and proxy.poll() is None:proxy.terminate();proxy.wait(timeout=10)
 result['elapsed_seconds']=round(time.monotonic()-started,3);(out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
 print(json.dumps(result,indent=2))
