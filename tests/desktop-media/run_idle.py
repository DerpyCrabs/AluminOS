#!/usr/bin/env python3
"""Matched native idle A/B/A2 on an authenticated ARM image; no timed captures.

Only a copied boot-time scalar, fresh pinned VARS, private sockets and separate
capture/WAV/log paths differ. No browser, frontend or media bytes are replaced.
Failure preserves all output; this never grants video/full-case acceptance.
"""
import argparse,contextlib,hashlib,importlib.util,json,os,re,shlex,shutil,ssl,stat,struct,subprocess,sys,tempfile,time,urllib.request
from pathlib import Path
sys.dont_write_bytecode=True
ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
oracle=load('mode_oracle',Path(__file__).with_name('mode_oracle.py'))
mode=load('vnc_mode',ROOT/'scripts/test-gpu-mode.py')
native=load('mode_native',ROOT/'tests/desktop-media/native_oracle.py')
accounting=load('idle_accounting',Path(__file__).with_name('idle_oracle.py'))
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
 p=argparse.ArgumentParser();p.add_argument('boot',type=Path);p.add_argument('output',type=Path);p.add_argument('--seconds',type=int,default=20);p.add_argument('--settle',type=int,default=8);a=p.parse_args()
 if not 10<=a.seconds<=60 or not 5<=a.settle<=30:raise ValueError('bounded measurement/settle duration required')
 boot,out=a.boot.resolve(),a.output.resolve()
 if os.uname().machine!='aarch64':raise ValueError('ARM-only runner')
 if not any(out.is_relative_to(ROOT/name) for name in ('target','artifacts')):raise ValueError('checkout-root ignored output required')
 out.mkdir(parents=True,exist_ok=False)
 https=out/'https';https.mkdir()
 for name in ('ca.pem','server.pem','server.key','https-root.der','https-nonce'):
  shutil.copyfile(boot/'https'/name,https/name)
  if name.endswith('.key'):(https/name).chmod(0o600)
 words=shlex.split((boot/'command.txt').read_text());assert words[:1]==['cd'] and words[2]=='&&'
 args=words[3:];env=dict(os.environ,ALUMINOS_DERP_ORIGIN='http://127.0.0.1:31983')
 with urllib.request.urlopen(env['ALUMINOS_DERP_ORIGIN']+'/api/files?virtual_browser=true&dir=&offset=0',timeout=2) as response:
  listing=response.read(65537)
 if len(listing)>65536:raise ValueError('host fixture listing too large')
 (out/'backend-input.json').write_bytes(listing)
 oracle.backend_fixture(json.loads(listing))
 if args[0].startswith('LD_LIBRARY_PATH='):env['LD_LIBRARY_PATH']=args.pop(0).split('=',1)[1]
 assert args[args.index('-accel')+1]=='kvm' and args[args.index('-m')+1]=='8192M' and args[args.index('-smp')+1]=='4'
 assert 'aarch64' in args[0]
 expected=(boot/'qemu-binary.sha256').read_text().split()[0]
 if sha(Path(args[0]))!=expected:raise ValueError('frozen QEMU binary changed')
 while '-qmp' in args:i=args.index('-qmp');del args[i:i+2]
 args=[word for word in args if word!='-S']
 disks=[(i,x) for i,x in enumerate(args) if 'file=fat:ro:' in x];assert len(disks)==1
 index,argument=disks[0];original=Path(argument.split('file=fat:ro:',1)[1]);fat=out/'fat';fat.mkdir();hashes={}
 for line in (boot/'image.sha256').read_text().splitlines():
  digest,name=line.split(maxsplit=1);name=name.lstrip('*');relative=Path(name)
  if relative.is_absolute() or '..' in relative.parts:raise ValueError('escaping FAT manifest')
  source=original/relative
  if source.is_symlink() or not stat.S_ISREG(source.lstat().st_mode) or sha(source)!=digest:raise ValueError('original FAT input changed')
  destination=fat/relative;destination.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(source,destination);hashes[name]=digest
 assert set(hashes)=={'kernel','limine.conf','launch-contract','EFI/BOOT/BOOTAA64.EFI','boot-time','https-root.der','https-nonce','browser-resources.tar'}
 if (fat/'launch-contract').read_bytes()!=(ROOT/'board/qemu-virt/browser-desktop-media-launch-contract.txt').read_bytes():raise ValueError('combined profile required')
 contract=dict(line.split('=',1) for line in (fat/'launch-contract').read_text().splitlines() if '=' in line)
 if expected!=contract['qemu-sha256']:raise ValueError('QEMU differs from closed combined pin')
 library=Path(env['LD_LIBRARY_PATH'])/'libslirp.so.0'
 if sha(library)!=contract['libslirp-sha256']:raise ValueError('actual loaded slirp differs from combined pin')
 for i,arg in enumerate(args):
  if 'if=pflash' in arg and 'readonly=on' in arg and sha(Path(arg.split('file=',1)[1]))!=contract['aavmf-code-sha256']:raise ValueError('frozen firmware CODE changed')
  if arg=='-L' and sha(Path(args[i+1])/'vgabios-ramfb.bin')!=contract['ramfb-legacy-rom-sha256']:raise ValueError('frozen ROM changed')
 now=int(time.time())
 for name in ('server.pem','ca.pem'):
  certificate=ssl._ssl._test_decode_cert(str(https/name))
  if not ssl.cert_time_to_seconds(certificate['notBefore'])<=now<ssl.cert_time_to_seconds(certificate['notAfter']):raise ValueError('replay certificate outside validity')
 if ssl.PEM_cert_to_DER_cert((https/'ca.pem').read_text())!=(fat/'https-root.der').read_bytes():raise ValueError('guest/fixture root mismatch')
 old=int.from_bytes((fat/'boot-time').read_bytes(),'little');(fat/'boot-time').write_bytes(now.to_bytes(8,'little'))
 (out/'clock-provenance.json').write_text(json.dumps({'original':old,'prelaunch':now,'policy':'only copied boot-time scalar changes; xtask prelaunch policy'},indent=2))
 args[index]=argument.replace(str(original),str(fat))
 for i,arg in enumerate(args):
  if 'if=pflash' in arg and 'readonly=on' not in arg:
   source=arg.split('file=',1)[1];mode.fresh_arm_vars(boot,out/'VARS.fd');args[i]=arg.replace(source,str(out/'VARS.fd'))
  if arg.startswith('wav,id=audio0,path='):args[i]='wav,id=audio0,path='+str(out/'audio.wav')
 assert sum(arg.startswith('wav,id=audio0,path=') for arg in args)==1
 frozen=boot.parent/'source';fixture=frozen/'xtask/https_fixture.py'
 manifest=json.loads((boot.parent/'source-manifest.json').read_text())['files']
 if sha(fixture)!=manifest['xtask/https_fixture.py']:raise ValueError('frozen fixture changed')
 shutil.copyfile(Path(__file__),out/'executed-helper.py');shutil.copyfile(Path(__file__).with_name('mode_oracle.py'),out/'executed-oracle.py')
 verifier_dependencies={}
 for relative in ['idle_oracle.py']:
  source=Path(__file__).parent/relative;destination=out/'executed-verifier'/relative
  destination.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(source,destination);verifier_dependencies[relative]=sha(source)
 (out/'inputs.json').write_text(json.dumps({'boot':str(boot),'original_image_sha256':hashes,'source_manifest':str(boot.parent/'source-manifest.json'),'fixture_sha256':sha(fixture),'qemu_sha256':expected,'libslirp_path':str(library.resolve()),'libslirp_sha256':sha(library),'helper_sha256':sha(Path(__file__)),'oracle_sha256':sha(Path(__file__).with_name('mode_oracle.py')),'verifier_dependencies':verifier_dependencies},indent=2))
 result={'measurement_acceptance':False,'video_acceptance':False,'full_case_acceptance':False,'phases':[],'usability':[]};server=process=None
 try:
  with (https/'requests.log').open('wb') as requests:
   server=subprocess.Popen([sys.executable,str(fixture),'serve_desktop_media',str(https)],env=env,stdout=requests,stderr=(https/'stderr.log').open('wb'))
   deadline=time.monotonic()+10
   while not (https/'ready').exists():
    if server.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned fixture failed readiness')
    time.sleep(.05)
   if (https/'ready').read_text()!=f'{server.pid}\n':raise ValueError('fixture PID mismatch')
   with tempfile.TemporaryDirectory(prefix='aluminos-idle-') as sockets:
    qmp=Path(sockets)/'qmp';args+=['-S','-qmp',f'unix:{qmp},server=on,wait=off']
    (out/'argv.json').write_text(json.dumps(args,indent=2))
    with (out/'serial.log').open('wb') as serial,(out/'stderr.log').open('wb') as error:
     process=subprocess.Popen(args,stdout=serial,stderr=error,cwd=out,env=env)
     with mode.connect(qmp,process) as peer,(out/'qmp.jsonl').open('w') as transcript,contextlib.ExitStack() as cleanup:
      reader=peer.makefile('rb');sequence=0;packets=[]
      def receive():
       line=reader.readline()
       if not line:raise RuntimeError('QMP disconnected')
       value=json.loads(line);packets.append(value);transcript.write(json.dumps(value)+'\n');transcript.flush();return value
      assert 'QMP' in receive()
      def call(name,arguments=None):
       nonlocal sequence
       sequence+=1;identity=str(sequence);request={'execute':name,'arguments':arguments or {},'id':identity}
       value={'host_ns':time.monotonic_ns(),'host-command':request};packets.append(value);transcript.write(json.dumps(value)+'\n');transcript.flush();peer.sendall(json.dumps(request).encode()+b'\n')
       while True:
        value=receive()
        if value.get('id')==identity:
         if 'error' in value:raise RuntimeError(value)
         return value['return']
      def shutdown():
       if process.poll() is None:
        try:call('quit');process.wait(timeout=10);result['quit_acknowledged']=True
        except Exception as error:result['quit_error']=str(error)
      cleanup.callback(shutdown)
      def text():return (out/'serial.log').read_text(errors='replace')
      def requests_text():return (https/'requests.log').read_text()
      def capture(name):
       path=out/name;call('screendump',{'filename':str(path)});return path.read_bytes()
      capture_sequence=0
      def wait(name,predicate,timeout=30):
       nonlocal capture_sequence
       capture_sequence+=1;name=f'{capture_sequence:03}-{name}'
       until=time.monotonic()+timeout;attempt=0;last=''
       while time.monotonic()<until:
        if process.poll() is not None or 'TEST FAIL' in text():raise RuntimeError('guest failed')
        try:
         data=capture(f'{name}-{attempt:03}.ppm');checked=text();value=predicate(data,checked)
         if value:
          if isinstance(value,dict):value.update(capture=f'{name}-{attempt:03}.ppm',serial_checked_end=len(checked))
          return value
        except ValueError as error:last=str(error)
        attempt+=1;time.sleep(.2)
       raise TimeoutError(f'{name}: {last}')
      def point(x,y):call('input-send-event',{'events':[{'type':'abs','data':{'axis':axis,'value':round(position*32767/(extent-1))}} for axis,position,extent in [('x',x,1024),('y',y,768)]]})
      def click(x,y):
       point(x,y)
       for down in [True,False]:call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
      def key(name,down):call('input-send-event',{'events':[{'type':'key','data':{'key':{'type':'qcode','data':name},'down':down}}]})
      def frame(data,s,view=None,popup=False,verify_body=True):
       width,height,pixels=oracle.parse(data)
       if (width,height)!=(1024,768):raise ValueError('fixed output required')
       if not oracle.shell.match_overlay(width,height,pixels,s,popup=popup):raise ValueError('shell source/output mismatch')
       if view is None:return True
       bodies=[proof for proof in oracle.shell.proofs(s) if proof[0]==view]
       if not bodies or not bodies[-1][3] or bodies[-1][2]<64 or not bodies[-1][4]:raise ValueError('no current visible app body')
       _,source,count,_,regions=bodies[-1]
       if verify_body and oracle.shell.fingerprint(pixels,width,height,regions)!=(source,count):raise ValueError('latest app body differs from scanout')
       left=min(x for x,y,w,h in regions);top=min(y for x,y,w,h in regions);right=max(x+w for x,y,w,h in regions);bottom=max(y+h for x,y,w,h in regions)
       viewports=re.findall(rf'Shell viewport view={view} width=(\d+) height=(\d+)(?=\s|$)',s)
       if not viewports or tuple(map(int,viewports[-1]))!=(right-left,bottom-top):raise ValueError('complete actual Page viewport required')
       body=b''.join(pixels[(y*width+left)*3:(y*width+right)*3] for y in range(top,bottom))
       return {'view':view,'content':[left,top,right-left,bottom-top],'body_sha256':hashlib.sha256(body).hexdigest(),'source_hash':source,'body_samples':count,'native_body_verified':verify_body}
      def usable(view,tab_x,expected_live):
       click(tab_x,20);point(1000,740);time.sleep(.3)
       # Focus can retain the prior scanout until content input paints. The
       # before ROI is only an RGB baseline, never proof of target readiness.
       # Both subsequent states require a fresh target-specific native paint
       # matching QMP, plus changed and exactly restored RGB respectively.
       before=wait(f'usable-{view}-before',lambda data,s:frame(data,s,view,verify_body=False));offset=len(text())
       content=before['content']
       def toggle():
        key('ctrl',True);time.sleep(.1);click(content[0]+152,content[1]+244);time.sleep(.1);key('ctrl',False);point(1000,740)
       toggle()
       def changed(data,s,want):
        if set(accounting.live_views(s))!=set(expected_live):raise ValueError('selection unexpectedly opened/closed a window')
        value=frame(data,s,view)
        fresh=[proof for proof in oracle.shell.proofs(s[offset:]) if proof[0]==view]
        if not fresh:raise ValueError('no app-specific paint after physical selection')
        if (value['body_sha256']!=before['body_sha256'])!=want:raise ValueError('physical selection state did not change/restore')
        return value
       selected=wait(f'usable-{view}-selected',lambda data,s:changed(data,s,True))
       offset=len(text());toggle();restored=wait(f'usable-{view}-restored',lambda data,s:changed(data,s,False))
       record={'view':view,'before':before,'selected':selected,'restored':restored};result['usability'].append(record);return record
      call('qmp_capabilities');call('cont')
      cpus=call('query-cpus-fast')
      if len(cpus)!=1 or cpus[0]['cpu-index']!=0:raise ValueError('exactly one QEMU vCPU required')
      tid=int(cpus[0]['thread-id']);ticks=os.sysconf('SC_CLK_TCK');process_root=Path('/proc')/str(process.pid)
      (out/'host.json').write_text(json.dumps({'uname':list(os.uname()),'clock_ticks':ticks,'qemu_pid':process.pid,'vcpu_tid':tid,'qemu_affinity':sorted(os.sched_getaffinity(process.pid)),'vcpu_affinity':sorted(os.sched_getaffinity(tid))},indent=2))
      wait('initial',lambda data,s:'shell-start status=0' in s and frame(data,s),60)
      def launch(expected_view):
       click(85,20);wait(f'popup-{expected_view}',lambda data,s:frame(data,s,popup=True));click(180,310)
       wait(f'launch-{expected_view}',lambda data,s:native.launch_prerequisites(s,requests_text(),expected_view) and frame(data,s,expected_view),40)
      def snapshot():
       start=time.monotonic_ns();p=(process_root/'stat').read_text();v=(process_root/'task'/str(tid)/'stat').read_text()
       inodes=set()
       for fd in (process_root/'fd').iterdir():
        try:
         target=os.readlink(fd)
         if target.startswith('socket:['):inodes.add(int(target[8:-1]))
        except (OSError,ValueError):pass
       tcp=accounting.tcp_owned((process_root/'net/tcp').read_text(),inodes,18444)
       try:sched=(process_root/'task'/str(tid)/'schedstat').read_text().strip()
       except OSError:sched=None
       load=Path('/proc/loadavg').read_text().split()[:3]
       end=time.monotonic_ns()
       return {'monotonic_ns':(start+end)//2,'read_span_ns':end-start,'process':accounting.parse_stat(p),'vcpu':accounting.parse_stat(v),'raw_process_stat':p.strip(),'raw_vcpu_stat':v.strip(),'vcpu_schedstat':sched,'owned_fixture_tcp':tcp,'host_loadavg':load}
      def measure(label,views):
       # Warmup and all UI/capture/monitor work are outside timed intervals.
       time.sleep(a.settle)
       if call('query-status')['status']!='running':raise ValueError('guest not running before measurement')
       prior=text();prior_requests=requests_text();live=accounting.live_views(prior)
       if live!={view:True for view in views}:raise ValueError('exact usable live window set required')
       phase={'label':label,'expected_views':views,'serial_start':len(prior),'requests_start':len(prior_requests),'complete':False,'samples':[]};result['phases'].append(phase)
       with (out/f'{label}-samples.jsonl').open('w') as samples:
        first=snapshot();phase['samples'].append(first);samples.write(json.dumps(first)+'\n');samples.flush();deadline=first['monotonic_ns']+a.seconds*1_000_000_000
        while phase['samples'][-1]['monotonic_ns']<deadline:
         time.sleep(min(1,max(0,(deadline-time.monotonic_ns())/1e9)))
         row=snapshot();phase['samples'].append(row);samples.write(json.dumps(row)+'\n');samples.flush()
         if process.poll() is not None:raise RuntimeError('QEMU exited during measurement')
       following=text();following_requests=requests_text();phase['serial_end']=len(following);phase['requests_end']=len(following_requests)
       phase['cpu']=accounting.cpu_delta(phase['samples'],ticks)
       phase['metrics']=accounting.metrics(prior,following[len(prior):]);phase['network']=accounting.network(prior_requests,following_requests[len(prior_requests):])
       if accounting.live_views(following)!=live:raise ValueError('live windows changed during measurement')
       accounting.quiet_interval(packets,phase['samples'][0]['monotonic_ns'],phase['samples'][-1]['monotonic_ns'])
       phase['complete']=True;(out/'progress.json').write_text(json.dumps(result,indent=2))
       print(f"{label} complete processCPU={phase['cpu']['process_cpu_percent']:.3f}% vCPU={phase['cpu']['vcpu_cpu_percent']:.3f}%",flush=True)
       return phase
      launch(3);usable(3,420,[3]);measure('A1',[3])
      # Keep the newly launched second app foreground. A separate preserved
      # cross-focus negative is not part of this count-only baseline. Each
      # app still must prove real input, fresh paint and exact restoration.
      launch(4);usable(4,595,[3,4]);measure('B',[3,4])
      # Physical native close outside the measurement. Require engine GC/FIFO
      # and actual removal, rather than treating a hidden window as retired.
      key('ctrl',True);key('w',True);key('w',False);key('ctrl',False)
      wait('closed-4',lambda data,s:oracle.shell.retired(s,4) and frame(data,s,3),30)
      usable(3,420,[3]);measure('A2',[3])
      call('quit');assert process.wait(timeout=10)==0;result['quit_acknowledged']=True
      oracle.quit_acknowledged(packets)
      for phase in result['phases']:accounting.quiet_interval(packets,phase['samples'][0]['monotonic_ns'],phase['samples'][-1]['monotonic_ns'])
      result['measurement_acceptance']=True
 except Exception as error:result['error']=str(error);raise
 finally:
  if process and process.poll() is None:
   process.terminate()
   try:process.wait(timeout=5)
   except subprocess.TimeoutExpired:process.kill();process.wait()
  if server and server.poll() is None:server.terminate();server.wait(timeout=5)
  result['qemu_exit']=process.returncode if process else None
  for name,digest in hashes.items():
   if sha(original/name)!=digest:raise ValueError('original image changed during replay')
  (out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
 return result
if __name__=='__main__':
 try:
  result=main();print(json.dumps({'measurement_acceptance':result['measurement_acceptance'],'phases':[{key:value for key,value in phase.items() if key!='samples'} for phase in result['phases']]},indent=2))
 except Exception as error:print(f'Idle baseline failed: {error}',file=sys.stderr);raise
