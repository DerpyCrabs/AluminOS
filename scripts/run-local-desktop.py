#!/usr/bin/env python3
"""Launch the KVM desktop against an existing app server (default localhost:3001).

The application server is never started, stopped or reconfigured. QEMU alone
uses a 1:1 X11 pixel buffer; no host display/window settings are changed.
Stop the previously owned VM/gateway before launching another instance.
"""
import argparse,hashlib,http.client,importlib.util,json,os,shutil,socket,ssl,struct,subprocess,time
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1];BASE=ROOT/'target/local-current-desktop';RUNTIME=BASE/'runtime'
_spec=importlib.util.spec_from_file_location('desktop_gateway',ROOT/'xtask/https_fixture.py')
_gateway=importlib.util.module_from_spec(_spec);_spec.loader.exec_module(_gateway)
KVM_CPU='host,migratable=off,invtsc=on,vmware-cpuid-freq=on,tsc-deadline=on,enforce'
def sha(p):return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def record(p,value):Path(p).write_text(json.dumps(value,indent=2)+'\n')
def expected(key):return next(line.split('=',1)[1] for line in (ROOT/'xtask/dependencies.txt').read_text().splitlines() if line.startswith(key+'='))
class Qmp:
 def __init__(self,path,log):
  self.socket=socket.socket(socket.AF_UNIX);self.socket.settimeout(10);self.socket.connect(str(path));self.stream=self.socket.makefile('rwb');self.log=Path(log);self.seq=0
  self.receive();self.call('qmp_capabilities')
 def receive(self):
  line=self.stream.readline()
  if not line:raise RuntimeError('QMP disconnected')
  value=json.loads(line)
  with self.log.open('a') as f:f.write(json.dumps({'received':value,'ns':time.time_ns()})+'\n')
  return value
 def call(self,name,arguments=None):
  self.seq+=1;request={'execute':name,'arguments':arguments or {},'id':self.seq}
  with self.log.open('a') as f:f.write(json.dumps({'sent':request,'ns':time.time_ns()})+'\n')
  self.stream.write(json.dumps(request).encode()+b'\n');self.stream.flush()
  while True:
   value=self.receive()
   if value.get('id')==self.seq:
    if 'error' in value:raise RuntimeError(value)
    return value['return']
 def close(self):self.stream.close();self.socket.close()
def desktop_environment(source):
 environment=dict(source,NODE_ENV='production',GDK_BACKEND='x11',GDK_SCALE='1',GDK_DPI_SCALE='1')
 for key in ('LD_LIBRARY_PATH','LD_PRELOAD','LD_AUDIT'):environment.pop(key,None)
 return environment

def launch(gui, original, server, cpus=4):
 children=[]
 try:return _launch(gui,original,server,children,cpus)
 except BaseException:
  for child in reversed(children):
   if child.poll() is None:
    child.terminate()
    try:child.wait(timeout=10)
    except subprocess.TimeoutExpired:child.kill();child.wait()
  raise

def _launch(gui, original, server, children, cpus=4):
 if type(cpus) is not int or cpus not in (1,4):raise ValueError("desktop CPU count must be 1 or 4")
 original=Path(original).resolve();manifest=json.loads((original/'local-desktop-original-manifest.json').read_text())
 for name,row in manifest['files'].items():
  path=original/'fat'/name
  if Path(name).is_absolute() or '..' in Path(name).parts or path.is_symlink():raise ValueError('image manifest path escapes frozen FAT')
  assert sha(path)==row['sha256'],name
 for name in ('https-root.der','https-nonce'):assert (original/'https'/name).read_bytes()==(original/'fat'/name).read_bytes()
 assert (original/'fat/launch-contract').read_bytes()==(ROOT/'board/qemu-q35/local-desktop-launch-contract.txt').read_bytes()
 qemu=ROOT/'target/x86-desktop-input-build/build/qemu-system-x86_64';assert sha(qemu)==expected('qemu_x86_desktop_input_binary')
 assert sha('/usr/lib/libslirp.so.0')==expected('libslirp_x86_desktop_audio_shared')
 server=_gateway.app_server_origin(server)
 from urllib.parse import urlsplit
 origin=urlsplit(server)
 connection=(http.client.HTTPSConnection if origin.scheme=='https' else http.client.HTTPConnection)(origin.hostname,origin.port,timeout=5)
 connection.request('GET','/api/config');response=connection.getresponse();response.read();connection.close()
 if response.status!=200:raise RuntimeError('application server /api/config returned '+str(response.status))
 environment=desktop_environment(os.environ)
 with socket.socket() as available:
  available.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1);available.bind(('127.0.0.1',18444))
 run=ROOT/'target'/('lq-'+str(time.time_ns()));run.mkdir()
 shutil.copytree(original/'https',run/'https')
 fixture=ROOT/'xtask/https_fixture.py'
 env=dict(environment,ALUMINOS_APP_SERVER=server)
 for key in ('ALUMINOS_PAGE_LOAD','ALUMINOS_AUDIO_CODEC','ALUMINOS_DERP_ROOT','ALUMINOS_DERP_ORIGIN'):env.pop(key,None)
 with (run/'gateway.log').open('wb') as out:
  fixture_process=subprocess.Popen(['python3','-B',str(fixture),'serve_desktop_client',str(run/'https')],cwd=run,env=env,stdout=out,stderr=subprocess.STDOUT,start_new_session=True)
 children.append(fixture_process)
 fixture_pid=fixture_process.pid
 until=time.monotonic()+15
 while True:
  try:
   trust=ssl.create_default_context(cafile=str(run/'https/ca.pem'))
   with socket.create_connection(('127.0.0.1',18444),timeout=1) as raw:
    with trust.wrap_socket(raw,server_hostname='aluminos.test'):pass
   break
  except OSError:
   if fixture_process.poll() is not None or time.monotonic()>=until:raise
   time.sleep(.1)
 shutil.copytree(original/'fat',run/'fat')
 before=int.from_bytes((run/'fat/boot-time').read_bytes(),'little');fresh=int(time.time())
 (run/'fat/boot-time').chmod(0o600);(run/'fat/boot-time').write_bytes(struct.pack('<Q',fresh));(run/'fat/boot-time').chmod(0o444)
 for name,row in manifest['files'].items():
  if name!='boot-time':assert sha(run/'fat'/name)==row['sha256'],name
 record(run/'clock-provenance.json',{'original':before,'fresh':fresh,'only_changed_fat_file':'boot-time','original_manifest':manifest})
 code=ROOT/'toolchains/firmware/evidence/artifacts/OVMF_CODE_4M.no-net.fd';vars=ROOT/'toolchains/firmware/evidence/artifacts/OVMF_VARS_4M.no-net.fd'
 assert sha(code)==expected('OVMF_CODE_4M.no-net.fd') and sha(vars)==expected('OVMF_VARS_4M.fd')
 shutil.copyfile(code,run/'CODE.fd');shutil.copyfile(vars,run/'VARS.fd');(run/'VARS.fd').chmod(0o600)
 subprocess.run(['python3',str(ROOT/'board/qemu-q35/spcr.py'),str(run)],check=True)
 roms=BASE/'qemu-roms'
 if not roms.exists():subprocess.run(['python3',str(ROOT/'toolchains/qemu/slirp/rom-snapshot.py'),str(ROOT/'target/x86-desktop-audio-build/src/pc-bios'),str(roms),str(BASE/'qemu-roms.json')],check=True)
 assert sha(BASE/'qemu-roms.json')==expected('qemu_deadline_rom_manifest')
 args=[str(qemu),'-machine','pc-q35-8.2,acpi=on','-accel','kvm','-cpu',KVM_CPU,
 '-device','isa-debug-exit,iobase=0xf4,iosize=0x04','-m','8192M','-smp',str(cpus),'-display','gtk' if gui else 'none','-monitor','none','-nic','none','-no-reboot',
 '-drive',f'if=pflash,format=raw,readonly=on,file={run}/CODE.fd','-drive',f'if=pflash,format=raw,file={run}/VARS.fd',
 '-drive',f'if=none,id=esp,format=raw,readonly=on,file=fat:ro:{run}/fat','-device','virtio-blk-pci,drive=esp',
 '-device','virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off','-vga','none',
 '-device','virtio-keyboard-pci,disable-legacy=on,disable-modern=off','-device','virtio-tablet-pci,disable-legacy=on,disable-modern=off',
 '-audiodev','pipewire,id=audio0' if gui else f'wav,id=audio0,path={run}/audio.wav','-device','virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off',
 '-netdev','user,id=net0','-device','virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=',
 '-L',str(roms),'-qmp',f'unix:{run}/qmp.sock,server=on,wait=off','-name','AluminOS x86 desktop']+(run/'uart.args').read_text().splitlines()
 record(run/'argv.json',args)
 shutil.copyfile(__file__,run/'executed-launcher.py')
 with (run/'serial.log').open('wb') as out,(run/'stderr.log').open('wb') as err:
  process=subprocess.Popen(args,cwd=run,env=environment,stdout=out,stderr=err,start_new_session=True)
 children.append(process)
 record(run/'processes.json',{'qemu':process.pid,'app_server':server,'fixture':fixture_pid,'fixture_cwd':str(run),'fixture_script':str(fixture),'host_pixel_scale':1,'gui':gui,'qemu_sha256':sha(qemu),'source_invocation':manifest['source_invocation']})
 until=time.monotonic()+15
 while not (run/'qmp.sock').exists():
  if process.poll() is not None or time.monotonic()>=until:raise RuntimeError((run/'stderr.log').read_text())
  time.sleep(.1)
 q=Qmp(run/'qmp.sock',run/'qmp.jsonl');assert q.call('query-status')['running'];assert q.call('query-kvm')['enabled'];q.close()
 (BASE/'current-run.txt').write_text(str(run)+'\n');print(run,flush=True)
if __name__=='__main__':
 p=argparse.ArgumentParser();p.add_argument('--gui',action='store_true');p.add_argument('--image',type=Path,default=BASE/'image-current');p.add_argument('--server',default=_gateway.DEFAULT_APP_SERVER);p.add_argument('--cpus',type=int,choices=(1,4),default=4);a=p.parse_args();launch(a.gui,a.image,a.server,a.cpus)
