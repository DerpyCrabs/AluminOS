#!/usr/bin/env python3
"""Replay an authenticated combined ARM image; real VNC modes then Derp PCM.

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
audio=load('mode_audio',Path(__file__).with_name('audio_oracle.py'))
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
 p=argparse.ArgumentParser();p.add_argument('boot',type=Path);p.add_argument('output',type=Path);a=p.parse_args()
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
 for relative in ['ended_player.py','fixtures/ended-player.json','fixtures/ended-player.rgb8']:
  source=Path(__file__).parent/relative;destination=out/'executed-verifier'/relative
  destination.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(source,destination);verifier_dependencies[relative]=sha(source)
 (out/'inputs.json').write_text(json.dumps({'boot':str(boot),'original_image_sha256':hashes,'source_manifest':str(boot.parent/'source-manifest.json'),'fixture_sha256':sha(fixture),'qemu_sha256':expected,'libslirp_path':str(library.resolve()),'libslirp_sha256':sha(library),'helper_sha256':sha(Path(__file__)),'oracle_sha256':sha(Path(__file__).with_name('mode_oracle.py')),'verifier_dependencies':verifier_dependencies},indent=2))
 result={'mode_acceptance':False,'post_mode_pcm':False,'video_acceptance':False,'full_case_acceptance':False,'modes':[]};server=process=None
 try:
  with (https/'requests.log').open('wb') as requests:
   server=subprocess.Popen([sys.executable,str(fixture),'serve_desktop_media',str(https)],env=env,stdout=requests,stderr=(https/'stderr.log').open('wb'))
   deadline=time.monotonic()+10
   while not (https/'ready').exists():
    if server.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned fixture failed readiness')
    time.sleep(.05)
   if (https/'ready').read_text()!=f'{server.pid}\n':raise ValueError('fixture PID mismatch')
   with tempfile.TemporaryDirectory(prefix='aluminos-combined-mode-') as sockets:
    qmp,vnc=Path(sockets)/'qmp',Path(sockets)/'vnc'
    args+=['-S','-qmp',f'unix:{qmp},server=on,wait=off','-vnc',f'unix:{vnc}']
    (out/'argv.json').write_text(json.dumps(args,indent=2))
    with (out/'serial.log').open('wb') as serial,(out/'stderr.log').open('wb') as error:
     process=subprocess.Popen(args,stdout=serial,stderr=error,cwd=out,env=env)
     with mode.connect(qmp,process) as peer,(out/'qmp.jsonl').open('w') as transcript,contextlib.ExitStack() as cleanup:
      reader=peer.makefile('rb');sequence=0;current=[1024,768]
      def receive():
       line=reader.readline()
       if not line:raise RuntimeError('QMP disconnected')
       value=json.loads(line);transcript.write(json.dumps(value)+'\n');transcript.flush();return value
      assert 'QMP' in receive()
      def call(name,arguments=None):
       nonlocal sequence
       sequence+=1;identity=str(sequence);request={'execute':name,'arguments':arguments or {},'id':identity}
       transcript.write(json.dumps({'host-command':request})+'\n');transcript.flush();peer.sendall(json.dumps(request).encode()+b'\n')
       while True:
        value=receive()
        if value.get('id')==identity:
         if 'error' in value:raise RuntimeError(value)
         return value['return']
      def shutdown():
       if process.poll() is None:
        try:
         call('quit');process.wait(timeout=10);result['quit_acknowledged']=True
        except Exception as error:result['quit_error']=str(error)
      cleanup.callback(shutdown)
      def text():return (out/'serial.log').read_text(errors='replace')
      def capture(name):
       path=out/name;call('screendump',{'filename':str(path)});return path.read_bytes()
      def wait(name,predicate,timeout=25):
       until=time.monotonic()+timeout;attempt=0;last=''
       while time.monotonic()<until:
        if process.poll() is not None or 'TEST FAIL' in text():raise RuntimeError('guest failed')
        try:
         data=capture(f'{name}-{attempt:03}.ppm');checked_serial=text();value=predicate(data,checked_serial)
         if value:
          if isinstance(value,dict):value.update(capture=f'{name}-{attempt:03}.ppm',serial_checked_end=len(checked_serial))
          return value
        except ValueError as error:last=str(error)
        attempt+=1;time.sleep(.2)
       raise TimeoutError(f'{name}: {last}')
      def click(x,y):
       events=[{'type':'abs','data':{'axis':axis,'value':round(position*32767/(extent-1))}} for axis,position,extent in [('x',x,current[0]),('y',y,current[1])]]
       call('input-send-event',{'events':events})
       for down in [True,False]:call('input-send-event',{'events':[{'type':'btn','data':{'button':'left','down':down}}]})
      def rendered(data,serial,view=None,popup=False):
       w,h,pixels=oracle.parse(data)
       if (w,h)!=tuple(current):return False
       return oracle.shell.match_overlay(w,h,pixels,serial,popup=popup) and (view is None or oracle.shell.match_body(w,h,pixels,serial,view=view))
      call('qmp_capabilities');call('cont')
      wait('initial',lambda data,s:'shell-start status=0' in s and rendered(data,s),60)
      click(85,20);wait('popup',lambda data,s:rendered(data,s,popup=True))
      click(180,310)
      wait('app',lambda data,s:native.launch_prerequisites(s,(https/'requests.log').read_text(),3) and rendered(data,s,view=3),40)
      identity=text();result['view']=3
      with mode.connect(vnc,process) as screen:
       assert mode.exact(screen,12)==b'RFB 003.008\n';screen.sendall(b'RFB 003.008\n')
       security=mode.exact(screen,mode.exact(screen,1)[0]);assert 1 in security
       screen.sendall(b'\x01');assert mode.exact(screen,4)==b'\0'*4;screen.sendall(b'\x01')
       header=mode.exact(screen,24);mode.exact(screen,struct.unpack('>I',header[20:])[0]);screen.sendall(struct.pack('>BBHi',2,0,1,-308))
       for width,height in [(800,600),(1280,720),(640,480),(1024,768)]:
        before=text();start=time.monotonic_ns();record={'width':width,'height':height,'serial_offset':len(before),'request_ns':start};result['modes'].append(record)
        screen.sendall(struct.pack('>BBHHBBIHHHHI',251,0,width,height,1,0,0,0,0,width,height,0));current[:]=[width,height]
        value=wait(f'mode-{width}x{height}',lambda data,s:oracle.frame(before,s[len(before):],data,width,height,3),20)
        record.update(value,checked_ns=time.monotonic_ns());(out/'progress.json').write_text(json.dumps(result,indent=2))
      result['mode_acceptance']=True
      after_modes=text();result['post_mode_serial_offset']=len(after_modes)
      content=result['modes'][-1]['content']
      # Authenticated four-row fixture: tone row center is244px below the
      # native content origin. Reflow may move that origin to (0,36).
      if content[2]<=152 or content[3]<=244:raise ValueError('fixture tone row outside measured app viewport')
      click(content[0]+152,content[1]+244)
      wait('audio',lambda data,s:oracle.progress(identity,s[len(after_modes):],3),30)
      result['pcm']=oracle.progress(identity,text()[len(after_modes):],3)
      rendered_media=wait('ended-player',lambda data,s:oracle.media_frame(s,data,4),15)
      shutil.copyfile(out/rendered_media['capture'],out/'final.ppm')
      result['final_serial_checked_end']=rendered_media['serial_checked_end']
      call('quit');result['quit_acknowledged']=True;assert process.wait(timeout=10)==0
      oracle.host_requests((https/'requests.log').read_text());result['waveform']=audio.check_wave(out/'audio.wav');result['post_mode_pcm']=True
 except Exception as error:
  result['error']=str(error);raise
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
 if result['mode_acceptance'] and result['post_mode_pcm']:
  result['independent']=oracle.qualify(out);(out/'qualified.json').write_text(json.dumps(result['independent'],indent=2))
 return result
if __name__=='__main__':
 try:print(json.dumps(main(),indent=2))
 except Exception as error:print(f'Combined mode verification failed: {error}',file=sys.stderr);raise
