#!/usr/bin/env python3
"""ARM-only image/provisioning lane for the shared remote desktop UX baseline.

Uses the existing ARM DesktopMedia profile unchanged. No local desktop feature,
input probe, SDK mutation, engine rebuild or cross-ISA timing equivalence claim.
"""
import argparse
from contextlib import contextmanager,nullcontext
import fcntl
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import socket
import subprocess
import time
import sys
sys.path.insert(0,str(Path(__file__).resolve().parent))
import strict_stop
from ports import require_port
metrics_spec=importlib.util.spec_from_file_location('desktop_ux_arm_metrics',Path(__file__).with_name('metrics.py'))
metrics=importlib.util.module_from_spec(metrics_spec);metrics_spec.loader.exec_module(metrics)

ROOT=Path(__file__).resolve().parents[2]
PLATFORM=Path('/home/crab/Projects/AluminOS-platform-d72254c1')
CANDIDATE='osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c'
RESERVE_COMMIT_CANDIDATE='osreservecommit-perf01@a809f323dfa9ec3a79dd6a3ef5804e287674cc5a90fc76a118e6bb4762addc42'
MEMORY_RUNTIME_CANDIDATE='contextinitialized-runtime01@cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411'
MEMORY_RESERVE_CANDIDATE='contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d'
IDLE_RETIREMENT_CANDIDATE='idle-retirement099-draft01@9671dfa1e2ff070f66ec3b0950ad9e519bdcc206639c6a277117bdc256302384'
DOCUMENT_JOIN_CANDIDATE='document-join9671-draft01@745cf09858e838b50cc3e06350f5aa2c0b9113a97f24d099e8c6d09df37bde37'
PARSER_ABORT_CANDIDATE='parser-abort745-draft01@0cdfaa87f122bd8c38582b778b7f95bd5af1885ed3ae5fc13ae374151d84179f'
GC_ENUMERATION_CANDIDATE='gc-enumeration0cdf-draft01@238df6324a417e6950f72108a9de1287bb55ac231a6c6a2d236c1a668de4b0ad'
COMPILER='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
COMMANDS='8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
AUDIO='a993ca7b844e132c599cdc2163f6aafda9ce74f2cd3998df1540aeaf06717113'
QEMU='37194bd1f3474a2b04fe375e3259ac8d816a690c9a49799f864bd331c4b773ee'
SLIRP='8323b74b15d0636350d559cdbf38ad9b8460f20580c1a45e9cad02ffe1164e0e'
CODE='edc5918cad7caa122afc3d35867a4ffd4b2dcd7f44a6122433315bfa17dbd943'
VARS='b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f'
ROM='547afbe25102dd113e6c6c20a84d135e252ad2ba0d35521c097abbe16b85c29a'
LIMINE=PLATFORM/'target/xtask/logs/run-1793421330902986012-947199/source/target/xtask/deps/limine-12.9.4/limine-binary.tar.xz'

def sha(path):
    with Path(path).open('rb') as source:return hashlib.file_digest(source,'sha256').hexdigest()
def record(path,value):Path(path).write_text(json.dumps(value,indent=2,sort_keys=True)+'\n')
def ignored(path):
    path=Path(path).resolve()
    if not any(path.is_relative_to(ROOT/name) for name in ('target','artifacts')):raise ValueError('owned ignored output required')
    return path

def selection(candidate=None,trial_store=None,platform_root=PLATFORM):
    candidate=CANDIDATE if candidate is None else candidate
    if candidate not in (CANDIDATE,RESERVE_COMMIT_CANDIDATE,MEMORY_RUNTIME_CANDIDATE,MEMORY_RESERVE_CANDIDATE,IDLE_RETIREMENT_CANDIDATE,DOCUMENT_JOIN_CANDIDATE,PARSER_ABORT_CANDIDATE,GC_ENUMERATION_CANDIDATE):raise ValueError('exact explicitly admitted ARM candidate required')
    if candidate!=CANDIDATE and trial_store is None:raise ValueError('nondefault candidate requires an explicit immutable trial store')
    store=Path(trial_store) if trial_store is not None else Path(platform_root)/'target/cxx-trials'
    if not store.is_absolute():raise ValueError('absolute trial store required')
    return candidate,store

def allocator_policy(candidate):
    return 'reserve/commit' if candidate in (RESERVE_COMMIT_CANDIDATE,MEMORY_RESERVE_CANDIDATE,IDLE_RETIREMENT_CANDIDATE,DOCUMENT_JOIN_CANDIDATE,PARSER_ABORT_CANDIDATE,GC_ENUMERATION_CANDIDATE) else 'eager'

def inputs(platform_root=PLATFORM,candidate=None,trial_store=None):
    base=Path(platform_root).resolve()
    candidate,store=selection(candidate,trial_store,base)
    return {'candidate':store/candidate.split('@',1)[0]/'descriptor.json',
        'compiler':base/'target/audio-cxx/work/host/usr/lib/llvm-19/bin/clang++',
        'commands':base/'target/audio-cxx/compile_commands.json',
        'audio':base/'target/audio-cxx/NativePlaybackStream-v6.o',
        'qemu':base/'target/audio-qemu-network/build/qemu-system-aarch64',
        'slirp':base/'target/audio-lib/libslirp.so.0.4.0',
        'code':ROOT/'toolchains/firmware/arm/evidence/artifacts/AAVMF_CODE.no-net.fd',
        'vars':ROOT/'toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd',
        'rom':ROOT/'toolchains/firmware/arm/qemu-evidence/vgabios-ramfb.bin'}

def inspect(assets,platform_root=PLATFORM,candidate=None,trial_store=None):
    if platform.machine()!='aarch64':raise RuntimeError('ARM lane requires an actual aarch64 host')
    candidate,store=selection(candidate,trial_store,platform_root)
    paths=inputs(platform_root,candidate,store)
    expected={'candidate':candidate.split('@')[1],'compiler':COMPILER,'commands':COMMANDS,'audio':AUDIO,
        'qemu':QEMU,'slirp':SLIRP,'code':CODE,'vars':VARS,'rom':ROM}
    rows={}
    for name,path in paths.items():
        digest=sha(path)
        if digest!=expected[name]:raise ValueError('authenticated ARM input mismatch: '+name)
        rows[name]={'path':str(path),'sha256':digest,'bytes':path.stat().st_size}
    assets=Path(assets).resolve()
    if not (assets/'index.html').is_file() or any(p.is_symlink() for p in assets.rglob('*')):raise ValueError('regular exact shared shell assets required')
    fd=os.open('/dev/kvm',os.O_RDWR)
    try:api=fcntl.ioctl(fd,0xae00,0)
    finally:os.close(fd)
    if api!=12:raise RuntimeError('unexpected KVM API')
    return {'target':'aarch64','host':platform.node(),'uname':list(platform.uname()),'host_cpus':os.cpu_count(),
        'loadavg':Path('/proc/loadavg').read_text().strip(),'meminfo':Path('/proc/meminfo').read_text(),
        'cpuinfo':Path('/proc/cpuinfo').read_text(),'kvm_api_version':api,'kvm_enabled_attestation':'query-kvm required at actual launch',
        'wall_ns':time.time_ns(),'monotonic_ns':time.monotonic_ns(),'inputs':rows,
        'shell_assets':{str(p.relative_to(assets)):sha(p) for p in sorted(assets.rglob('*')) if p.is_file()},
        'profile':{'case':'browser-desktop-media','shell':True,'input_probe':False,'guest_mib':8192,'guest_cpus':4,
            'accelerator':'kvm','cpu':'host','display':'none','local_desktop_feature':False,'verbose_diagnostics':True,
            'automatic_library_launch':False,'local_desktop_raster_demand_growth':False,
            'comparison':'per-platform current behavior; diagnostic/auto-launch/heap policy differs from x86 local desktop',
            'native_closure':candidate,'allocator_policy':allocator_policy(candidate),
            'native_adapter_capacity_delta':'ARM native adapter capacities unchanged; x86 native-capacity derivative is not substituted'}}

def build(assets,output,platform_root=PLATFORM,candidate=None,trial_store=None):
    candidate,store=selection(candidate,trial_store,platform_root)
    preflight=inspect(assets,platform_root,candidate,store)
    output=ignored(output);output.mkdir(parents=True,exist_ok=False)
    record(output/'preflight.json',preflight)
    base=Path(platform_root).resolve();paths=inputs(base,candidate,store)
    env=dict(os.environ,CARGO_BUILD_JOBS='2',CARGO_NET_OFFLINE='true',
        CARGO_HOME=os.environ.get('CARGO_HOME','/home/crab/Projects/AluminOS-parent-idle-review/target/cargo-home'),
        PATH='/home/crab/.cargo/bin:'+str(base/'target/platform-bin')+':'+os.environ.get('PATH',''),
        ALUMINOS_ARM_TRIAL_STORE=str(store),ALUMINOS_ARM_BROWSER_CANDIDATE=candidate,
        ALUMINOS_SHELL='1',ALUMINOS_AUDIO_BROWSER_MEMORY='8192',ALUMINOS_DERP_ORIGIN='http://127.0.0.1:31983',
        ALUMINOS_AUDIO_QEMU=str(paths['qemu']),ALUMINOS_AUDIO_SLIRP=str(paths['slirp']),
        ALUMINOS_AUDIO_PLATFORM=str(paths['audio'])+'@'+AUDIO,
        ALUMINOS_SHELL_COMPILE_COMMANDS=str(paths['commands']),ALUMINOS_SHELL_ASSETS=str(Path(assets).resolve()),
        ALUMINOS_LIMINE_ARCHIVE=str(LIMINE),ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS='0',ALUMINOS_NATIVE_IDLE_POLICY='legacy')
    for name in ('ALUMINOS_LOCAL_DESKTOP','ALUMINOS_SHELL_INPUT','ALUMINOS_PAGE_LOAD','ALUMINOS_INPUT_LATENCY',
        'ALUMINOS_DERP_ROOT','ALUMINOS_DEADLINE_TRACE','ALUMINOS_AUDIO_CONTROL_TEST','ALUMINOS_AUDIO_NEGATIVE',
        'ALUMINOS_AUDIO_LIFECYCLE','ALUMINOS_AUDIO_TEARDOWN','ALUMINOS_X86_BROWSER_CANDIDATE','ALUMINOS_X86_TRIAL_STORE'):
        env.pop(name,None)
    command=['/home/crab/.cargo/bin/cargo','+nightly-2026-10-26','xtask','build','--target','aarch64','--case','browser-desktop-media']
    record(output/'command.json',{'argv':command,'cwd':str(ROOT),'environment':{k:v for k,v in env.items() if k.startswith(('ALUMINOS_','CARGO_')) or k=='PATH'}})
    before=set((ROOT/'target/xtask/logs').glob('run-*'))
    with (output/'build.log').open('wb') as log:subprocess.run(command,cwd=ROOT,env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    created=set((ROOT/'target/xtask/logs').glob('run-*'))-before
    if len(created)!=1:raise RuntimeError('build invocation is ambiguous')
    invocation=created.pop();fat=invocation/'build/aarch64-browser-desktop-media/fat'
    if not fat.is_dir():
        candidates=list((invocation/'build').rglob('fat'))
        if len(candidates)!=1:raise RuntimeError('built FAT is ambiguous')
        fat=candidates[0]
    result={'invocation':str(invocation),'fat':str(fat),'kernel_sha256':sha(fat/'kernel'),
        'source_manifest_sha256':sha(invocation/'source-manifest.json'),
        'fat_files':{str(p.relative_to(fat)):{'sha256':sha(p),'bytes':p.stat().st_size} for p in sorted(fat.rglob('*')) if p.is_file()},
        'post_build_loadavg':Path('/proc/loadavg').read_text().strip(),'ready_to_launch':True,'launched':False}
    record(output/'image.json',result);print(json.dumps(result,indent=2))
    return result

def build_command(runtime,run,fat,width=1920,height=1080,cpus=4):
    if type(cpus) is not int or cpus not in (1,4):raise ValueError("desktop CPU count must be 1 or 4")
    runtime,run,fat=map(lambda p:Path(p).resolve(),(runtime,run,fat))
    if not 1<=width<=0xffffffff or not 1<=height<=0xffffffff:raise ValueError('invalid GPU extent')
    return [str(runtime/'qemu-system-aarch64'),'-machine','virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off',
        '-accel','kvm','-cpu','host','-m','8192M','-smp',str(cpus),'-display','none','-serial','stdio','-monitor','none','-nic','none','-no-reboot','-S',
        '-drive',f'if=pflash,format=raw,readonly=on,file={runtime}/CODE.fd','-drive',f'if=pflash,format=raw,file={run}/VARS.fd',
        '-drive',f'format=raw,readonly=on,file=fat:ro:{fat}',
        '-device',f'virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres={width},yres={height}',
        '-device','virtio-keyboard-pci,disable-legacy=on,disable-modern=off','-device','virtio-tablet-pci,disable-legacy=on,disable-modern=off',
        '-audiodev',f'wav,id=audio0,path={run}/audio.wav','-device','virtio-sound-pci,streams=1,audiodev=audio0,disable-legacy=on,disable-modern=off',
        '-netdev','user,id=net0','-device','virtio-net-pci,disable-legacy=on,disable-modern=off,netdev=net0,mac=52:54:00:12:34:56,romfile=',
        '-L',str(runtime/'roms'),'-qmp',f'unix:{run}/qmp.sock,server=on,wait=off','-vnc',f'unix:{run}/vnc.sock','-name','AluminOS Spark1 isolated ARM UX']

def freeze_runtime(output,platform_root=PLATFORM):
    output=ignored(output);output.mkdir(parents=True,exist_ok=False);(output/'roms').mkdir()
    paths=inputs(platform_root);mapping={'qemu':'qemu-system-aarch64','slirp':'libslirp.so.0','code':'CODE.fd','vars':'VARS.fd','rom':'roms/vgabios-ramfb.bin'}
    rows={}
    expected={'qemu':QEMU,'slirp':SLIRP,'code':CODE,'vars':VARS,'rom':ROM}
    for key,name in mapping.items():
        if sha(paths[key])!=expected[key]:raise ValueError('runtime input changed: '+key)
        source=paths[key];destination=output/name;shutil.copyfile(source,destination)
        destination.chmod(0o555 if key in ('qemu','slirp') else 0o444)
        rows[name]={'source':str(source),'sha256':sha(destination)}
    record(output/'manifest.json',{'architecture':'aarch64','files':rows,'libraries':'only pinned slirp copied; system host ELF closure remains recorded by ldd at launch'})
    print(output)

def load_flow():
    spec=importlib.util.spec_from_file_location('desktop_ux_shared_flow',Path(__file__).with_name('flow.py'))
    module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module

def environment(runtime):
    env=dict(os.environ,LD_LIBRARY_PATH=str(runtime),LC_ALL='C',PYTHONDONTWRITEBYTECODE='1')
    for key in ('DISPLAY','WAYLAND_DISPLAY','DBUS_SESSION_BUS_ADDRESS','LD_PRELOAD','LD_AUDIT','QEMU_AUDIO_DRV','QEMU_MODULE_DIR'):
        env.pop(key,None)
    return env

@contextmanager
def diagnostic_deadline():
    """Bound one host-only diagnostic, including event streams/partial reads.

    Run only on the main thread with no existing real-time alarm owner. Refuse
    unsupported contexts before touching QMP; never borrow another timer.
    """
    if signal.getitimer(signal.ITIMER_REAL)!=(0,0):raise RuntimeError('diagnostic real-time alarm already owned')
    def expired(_signal,_frame):raise TimeoutError('owned QMP diagnostic deadline exceeded')
    previous=signal.signal(signal.SIGALRM,expired)
    try:
        signal.setitimer(signal.ITIMER_REAL,3)
        yield
    finally:
        try:signal.setitimer(signal.ITIMER_REAL,0)
        finally:signal.signal(signal.SIGALRM,previous)


class Session:
    """ARM lifecycle around the shared Session protocol; owns exactly one VM."""
    def __init__(self,runtime,run,fat,http_log,width=1920,height=1080,stop=None,cpus=4):
        self.stop=stop if stop is not None else strict_stop.StopState()
        self.run_created=False
        self.process=None;self.adapter=None;self.mode_peer=None;self.files=[];self.closed=False
        if not self.stop.enabled:
            self._start(runtime,run,fat,http_log,width,height,cpus);return
        try:self._start(runtime,run,fat,http_log,width,height,cpus)
        except BaseException as error:
            self.stop.fail(error,'Session.startup')
            self.close()
            raise
    def _start(self,runtime,run,fat,http_log,width,height,requested_cpus):
        self.run=ignored(run);self.run.mkdir(parents=True,exist_ok=False)
        self.run_created=True
        self.runtime=Path(runtime).resolve();self.process=None;self.adapter=None;self.mode_peer=None;self.files=[];self.closed=False
        manifest=json.loads((self.runtime/'manifest.json').read_text())
        if manifest['architecture']!='aarch64':raise ValueError('ARM runtime required')
        for name,row in manifest['files'].items():
            path=self.runtime/name
            if path.is_symlink() or sha(path)!=row['sha256']:raise ValueError('runtime input changed: '+name)
        if sha(self.runtime/'qemu-system-aarch64')!=QEMU or sha(self.runtime/'libslirp.so.0')!=SLIRP:raise ValueError('wrong ARM QEMU/slirp')
        for name,digest in [('CODE.fd',CODE),('VARS.fd',VARS),('roms/vgabios-ramfb.bin',ROM)]:
            if sha(self.runtime/name)!=digest:raise ValueError('wrong ARM firmware/ROM')
        for name in ('qmp.sock','vnc.sock'):
            if len(str(self.run/name).encode())>=108:raise ValueError('owned Unix socket exceeds AF_UNIX path size')
        shutil.copyfile(self.runtime/'VARS.fd',self.run/'VARS.fd');(self.run/'VARS.fd').chmod(0o600)
        self.configuration={'target':'aarch64','run':str(self.run),'qmp':str(self.run/'qmp.sock'),
            'serial':str(self.run/'serial.log'),'http_log':str(Path(http_log).resolve()),'vnc':str(self.run/'vnc.sock')}
        argv=build_command(self.runtime,self.run,fat,width,height,requested_cpus);record(self.run/'argv.json',argv)
        record(self.run/'launch.json',{'host':platform.node(),'host_cpus':os.cpu_count(),'loadavg':Path('/proc/loadavg').read_text().strip(),
            'width':width,'height':height,'guest_cpus':requested_cpus,'memory_mib':8192,'cpu':'host','accelerator':'kvm',
            'input':'QMP absolute tablet+keyboard','frontend':'headless PPM guest scanout, no host compositor/scaling',
            'adapter_sha256':sha(__file__),'runtime_manifest_sha256':sha(self.runtime/'manifest.json'),
            'normal_profile_asymmetries':{'verbose_diagnostics':True,'auto_library_launch':False,'local_raster_demand_growth':False}})
        try:
            deps=subprocess.check_output(['ldd',str(self.runtime/'qemu-system-aarch64')],env=environment(self.runtime),text=True)
            (self.run/'ldd.txt').write_text(deps)
            import re
            libraries={}
            for name in re.findall(r'(?:=> )?(/[^ \n]+)',deps):
                path=Path(name).resolve()
                if path.is_file():libraries[str(path)]=sha(path)
            record(self.run/'host-libraries.json',libraries)
            self.files=[(self.run/name).open('wb') for name in ('serial.log','stderr.log')]
            self.process=subprocess.Popen(argv,cwd=self.run,env=environment(self.runtime),stdout=self.files[0],stderr=self.files[1],start_new_session=True)
            self.configuration['pid']=self.process.pid
            record(self.run/'process.json',{'pid':self.process.pid,'start_time_ticks':Path(f'/proc/{self.process.pid}/stat').read_text().split()[21]})
            deadline=time.monotonic()+15
            while not (self.run/'qmp.sock').exists():
                if self.process.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned ARM QEMU startup failed: '+(self.run/'stderr.log').read_text())
                time.sleep(.02)
            adapter_class=load_flow().Session
            if self.stop.enabled:
                # Own even a partially initialized peer if greeting/handshake fails.
                self.adapter=adapter_class.__new__(adapter_class)
                adapter_class.__init__(self.adapter,self.configuration)
            else:self.adapter=adapter_class(self.configuration)
            kvm=self.call('query-kvm')
            if kvm!={'enabled':True,'present':True}:raise RuntimeError('ARM baseline requires actual enabled KVM')
            preflight={'kvm':kvm,'status':self.call('query-status'),'cpus':self.call('query-cpus-fast'),
                'mice':self.call('query-mice'),'pci':self.call('query-pci')}
            record(self.run/'qmp-preflight.json',preflight) # Raw evidence before validation.
            cpus=preflight['cpus']
            if not isinstance(cpus,list) or len(cpus)!=requested_cpus or any(not isinstance(cpu,dict) for cpu in cpus):
                raise ValueError('actual CPU topology does not match requested count')
            if any(type(cpu.get('cpu-index')) is not int or type(cpu.get('thread-id')) is not int
                   or not 0<cpu['thread-id']<=0x7fffffff for cpu in cpus):
                raise ValueError('invalid actual vCPU thread identity')
            if sorted(cpu['cpu-index'] for cpu in cpus)!=list(range(requested_cpus)):
                raise ValueError('duplicate or missing vCPU index')
            self.vcpu_threads=tuple(cpu['thread-id'] for cpu in cpus)
            if len(set(self.vcpu_threads))!=requested_cpus:raise ValueError('duplicate vCPU thread identity')
            # Bind PID/TID/start identities before cont; no sampler thread yet.
            self.cpu_sampler=metrics.Sampler(self.process.pid,self.run/'metrics.jsonl',self.vcpu_threads)
            record(self.run/'session.json',self.configuration)
            self.call('cont')
        except BaseException:
            if not self.stop.enabled:self.close()
            raise
    @strict_stop.terminal
    def call(self,name,args=None):
        if name=='input-send-event':self.stop.input_allowed()
        sampler=getattr(self,'cpu_sampler',None)
        guard=sampler.input_guard() if name=='input-send-event' and sampler is not None else nullcontext()
        with guard:
            start=time.monotonic_ns()
            with (self.run/'qmp.jsonl').open('a') as log:log.write(json.dumps({'execute':name,'arguments':args or {},'sent_ns':start})+'\n')
            result=self.adapter.call(name,args)
            with (self.run/'qmp.jsonl').open('a') as log:log.write(json.dumps({'return':result,'execute':name,'received_ns':time.monotonic_ns()})+'\n')
            return result
    def serial(self):return (self.run/'serial.log').read_text(errors='replace')
    def requests(self):return self.adapter.requests()
    def capture(self,name):
        path=Path(name)
        path=(path if path.is_absolute() else self.run/path).with_suffix('.ppm').resolve()
        if not path.is_relative_to(self.run):raise ValueError('capture must remain inside owned run')
        path.parent.mkdir(parents=True,exist_ok=True);self.call('screendump',{'filename':str(path),'format':'ppm'});return path
    def alive(self):return self.process is not None and self.process.poll() is None
    def diagnose_failure(self,stages):
        """Use the existing owned peer once, after measurement and before quit.

        A timed-out buffered QMP reader cannot safely be reused for cleanup.
        Retire it and let close() reap only this Session's owned process.
        """
        result={'stages':stages,'command':'info registers','io_timeout_seconds':3,'deadline_seconds':3,
                'started_ns':time.monotonic_ns(),'transport_retired':False}
        adapter=self.adapter
        if adapter is None:
            result['error']='owned QMP peer unavailable'
        else:
            previous=adapter.socket.gettimeout()
            io_started=False
            try:
                with diagnostic_deadline():
                    io_started=True
                    adapter.socket.settimeout(3)
                    result['registers']=self.call('human-monitor-command',{'command-line':'info registers'})
            except (OSError,RuntimeError,ValueError) as error:
                result['error']=f'{type(error).__name__}: {error}'
                if io_started:
                    result['transport_retired']=True
                    try:adapter.socket.shutdown(socket.SHUT_RDWR)
                    except OSError:pass
                    try:adapter.close()
                    except (OSError,RuntimeError,ValueError) as close_error:result['close_error']=str(close_error)
                    finally:
                        adapter.socket.close();self.adapter=None
            finally:
                if io_started and self.adapter is adapter:adapter.socket.settimeout(previous)
        result['finished_ns']=time.monotonic_ns()
        record(self.run/'failure-registers.json',result)
        return result
    @staticmethod
    def monotonic_ns():return time.monotonic_ns()
    def __enter__(self):return self
    def __exit__(self,kind,error,traceback):
        if error is not None:self.stop.fail(error,'Session.context')
        self.close()
    def diagnose_strict(self):
        def observe():
            if self.adapter is None or getattr(self.adapter,'stream',None) is None:
                return {'error':'owned QMP peer unavailable'}
            return self.diagnose_failure(['strict-stop'])
        self.stop.diagnose_once(observe)
    def _close_strict(self):
        if self.closed:return
        # Diagnose before touching the owned transport; never reconnect.
        self.diagnose_strict()
        self.closed=True
        result={'qmp_quit_ack':False,'terminated':False}
        def attempt(where,operation):
            try:return operation()
            except BaseException as error:self.stop.teardown_error(error,where)
        if self.mode_peer is not None:
            attempt('mode-peer.close',self.mode_peer.close);self.mode_peer=None
        if self.adapter is not None:
            if self.alive():
                def quit_owned():self.call('quit');result['qmp_quit_ack']=True
                attempt('QMP.quit',quit_owned)
            attempt('adapter.close',self.adapter.close)
            peer_socket=getattr(self.adapter,'socket',None)
            if peer_socket is not None:attempt('adapter.socket.close',peer_socket.close)
            self.adapter=None
        if self.process is not None:
            if self.alive():
                try:self.process.wait(timeout=10)
                except BaseException as error:
                    if not isinstance(error,subprocess.TimeoutExpired):self.stop.teardown_error(error,'process.wait')
                    result['terminated']=True
                    attempt('process.terminate',self.process.terminate)
                    try:self.process.wait(timeout=5)
                    except BaseException as error:
                        if not isinstance(error,subprocess.TimeoutExpired):self.stop.teardown_error(error,'process.wait-terminated')
                        attempt('process.kill',self.process.kill)
                        attempt('process.reap',lambda:self.process.wait(timeout=5))
            result['exit_code']=self.process.returncode
            result['proc_gone']=not Path(f'/proc/{self.process.pid}').exists()
        self.stop.session_cleanup_passed=(result.get('proc_gone') is True and result.get('exit_code')==0 and not result['terminated'])
        for stream in self.files:attempt('stream.close',stream.close)
        if self.run_created:
            attempt('cleanup.receipt',lambda:record(self.run/'cleanup.json',result))
            attempt('stop.receipt',lambda:record(self.run/'strict-stop.json',self.stop.receipt()))
    def close(self):
        if getattr(getattr(self,'stop',None),'enabled',False):return self._close_strict()
        if self.closed:return
        self.closed=True;result={'qmp_quit_ack':False,'terminated':False}
        if self.mode_peer is not None:self.mode_peer.close();self.mode_peer=None
        if self.adapter is not None:
            if self.alive():
                try:self.call('quit');result['qmp_quit_ack']=True
                except (OSError,RuntimeError,ValueError):pass
            self.adapter.close();self.adapter=None
        if self.process is not None:
            if self.alive():
                try:self.process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    self.process.terminate();result['terminated']=True
                    try:self.process.wait(timeout=5)
                    except subprocess.TimeoutExpired:self.process.kill();self.process.wait()
            result['exit_code']=self.process.returncode
        for stream in self.files:stream.close()
        result['loadavg']=Path('/proc/loadavg').read_text().strip();record(self.run/'cleanup.json',result)

def run_flow(image_json,backend,runtime,output,width=1920,height=1080,strict_stop_plan=None,strict_stop_plan_sha256=None,cpus=4,stages=None):
    invocation={'image':str(Path(image_json).resolve()),'backend':str(Path(backend).resolve()),
                'runtime':str(Path(runtime).resolve()),'output':str(Path(output).resolve()),'width':width,'height':height,'cpus':cpus,'stages':stages}
    try:stop=strict_stop.admit(strict_stop_plan,strict_stop_plan_sha256,invocation,Path(__file__).parent)
    except BaseException as error:
        # Bad explicit metadata cannot claim/create an output directory. Retain
        # the unavailable-peer receipt on the exception and CLI transcript.
        if strict_stop_plan is not None or strict_stop_plan_sha256 is not None:
            rejected=strict_stop.StopState(True);rejected.fail(error,'strict.admission')
            rejected.diagnose_once(lambda:{'error':'owned QMP peer unavailable; no children admitted'})
            error.strict_stop_receipt=rejected.receipt()
            try:print(json.dumps({'strict_stop':error.strict_stop_receipt}),file=sys.stderr)
            except BaseException:pass
        raise
    if not stop.enabled:return _run_flow(image_json,backend,runtime,output,width,height,cpus=cpus,stages=stages)
    result=None
    try:
        result=_run_flow(image_json,backend,runtime,output,width,height,stop,cpus=cpus,stages=stages)
        return result
    except BaseException as error:
        stop.fail(error,'run_flow')
        raise
    finally:
        # If startup failed before a Session existed, no peer can be borrowed.
        stop.diagnose_once(lambda:{'error':'owned QMP peer unavailable; no Session established'})
        destination=Path(output)
        if getattr(stop,'output_created',False):
            try:
                if result is not None:
                    result['strict_stop']=stop.receipt();record(destination/'result.json',result)
                record(destination/'strict-stop.json',stop.receipt())
            except BaseException as error:stop.teardown_error(error,'run_flow.receipt')

def _run_flow(image_json,backend,runtime,output,width=1920,height=1080,stop=None,cpus=4,stages=None):
    import http.client
    import socket
    import ssl
    import struct
    from urllib.parse import urlsplit
    output=ignored(output);output.mkdir(parents=True,exist_ok=False)
    if stop is not None:stop.output_created=True
    backend=ignored(backend);image=json.loads(Path(image_json).read_text());source_fat=Path(image['fat'])
    config=json.loads((backend/'inputs.json').read_text());origin=urlsplit(config['origin'])
    if origin.hostname!='127.0.0.1' or origin.port in (None,3001):raise ValueError('dedicated owned loopback backend required')
    if config['command']!=[str(backend/'backend'),'--production','--config-path',str(backend/'config.json')] or config['cwd']!=str(backend):raise ValueError('owned backend command required')
    if sha(backend/'backend')!=config['backend']['sha256']:raise ValueError('backend bytes changed')
    for name,digest in config['frontend'].items():
        if sha(backend/'dist/client'/name)!=digest:raise ValueError('normal frontend changed: '+name)
    if sha(backend/'dist/client/assets/desktop-ux.html')!=config['standalone_browser']:raise ValueError('ordinary browser document changed')
    flow=load_flow()
    flow.validate_stage_assets(backend/'dist/client',stages)
    children=[];streams=[];cleanup=[]
    def spawn(name,argv,cwd,env):
        stream=(output/(name+'.log')).open('wb');streams.append(stream)
        child=subprocess.Popen(argv,cwd=cwd,env=env,stdout=stream,stderr=subprocess.STDOUT,start_new_session=True)
        children.append((name,child));return child
    def wait(condition,label):
        deadline=time.monotonic()+20
        while not condition():
            if any(child.poll() is not None for _,child in children):raise RuntimeError('owned child exited: '+label)
            if time.monotonic()>deadline:raise TimeoutError(label)
            time.sleep(.05)
    for name,expected in image['fat_files'].items():
        if sha(source_fat/name)!=expected['sha256']:raise ValueError('built image changed: '+name)
    require_port(origin.port)
    require_port(18444,reuse_address=True)
    try:
        env=environment(Path(runtime).resolve());env.pop('LD_LIBRARY_PATH',None);env['NODE_ENV']='production'
        env['CONFIG_PATH']=str(backend/'config.json');env['PORT']=str(origin.port)
        for key in ('MEDIA_DIR','EDITABLE_FOLDERS'):env.pop(key,None)
        spawn('backend',config['command'],backend,env)
        def app_ready():
            try:
                connection=http.client.HTTPConnection(origin.hostname,origin.port,timeout=1);connection.request('GET','/api/config')
                response=connection.getresponse();response.read();connection.close();return response.status==200
            except OSError:return False
        wait(app_ready,'normal native ARM application backend')
        fat=output/'fat';shutil.copytree(source_fat,fat);shutil.copytree(source_fat.parent/'https',output/'https')
        old=int.from_bytes((fat/'boot-time').read_bytes(),'little');fresh=int(time.time())
        (fat/'boot-time').chmod(0o600);(fat/'boot-time').write_bytes(struct.pack('<Q',fresh));(fat/'boot-time').chmod(0o444)
        for name,row in image['fat_files'].items():
            if name!='boot-time' and sha(fat/name)!=row['sha256']:raise ValueError('copied image changed: '+name)
        record(output/'clock-provenance.json',{'original':old,'fresh':fresh,'only_changed_fat_file':'boot-time','image':image})
        gateway=ROOT/'xtask/https_fixture.py';gateway_env=dict(env,ALUMINOS_APP_SERVER=config['origin'])
        for key in ('ALUMINOS_DERP_ORIGIN','ALUMINOS_DERP_ROOT','ALUMINOS_PAGE_LOAD','ALUMINOS_AUDIO_CODEC'):gateway_env.pop(key,None)
        spawn('gateway',['python3','-B',str(gateway),'serve_desktop_client',str(output/'https')],output,gateway_env)
        trust=ssl.create_default_context(cafile=str(output/'https/ca.pem'))
        def tls_ready():
            try:
                with socket.create_connection(('127.0.0.1',18444),timeout=1) as raw:
                    with trust.wrap_socket(raw,server_hostname='aluminos.test'):return True
            except OSError:return False
        wait(tls_ready,'owned authenticated HTTPS gateway')
        record(output/'owned-processes.json',{name:child.pid for name,child in children})
        record(output/'executed-sources.json',{str(path.relative_to(ROOT)):sha(path) for path in
            (Path(__file__),Path(__file__).with_name('flow.py'),Path(__file__).with_name('oracle.py'),Path(__file__).with_name('display.py'),Path(__file__).with_name('metrics.py'),Path(__file__).with_name('ports.py'),Path(__file__).with_name('topology.py'),Path(__file__).with_name('media_controls.py'),gateway)})
        with Session(runtime,output/'vm',fat,output/'gateway.log',width,height,cpus=cpus,**({'stop':stop} if stop is not None else {})) as session:
            spec=importlib.util.spec_from_file_location('desktop_ux_display',Path(__file__).with_name('display.py'))
            display=importlib.util.module_from_spec(spec);spec.loader.exec_module(display)
            session.mode_peer=display.negotiate(session,width,height,require_shell_paint=True)
            import topology
            record(session.run/'topology.json',topology.validate(session.serial(),session.call('query-cpus-fast'),cpus))
            with session.cpu_sampler:
                result=flow.run(session,backend/'library',config['origin'],output/'vm/flow',stages)
            failed=[row['stage'] for row in result['stages'] if row['status']!='passed']
            if failed:
                if stop is not None:
                    stop.fail(RuntimeError('failed required stages: '+','.join(failed)),'run_flow.stages')
                    session.diagnose_strict()
                else:session.diagnose_failure(failed)
        record(output/'result.json',result);return result
    except BaseException as error:
        if stop is not None:
            stop.fail(error,'run_flow.owned')
            stop.diagnose_once(lambda:{'error':'owned QMP peer unavailable; no Session established'})
        raise
    finally:
        for name,child in reversed(children):
            if stop is None:
                if child.poll() is None:
                    child.terminate()
                    try:child.wait(timeout=10)
                    except subprocess.TimeoutExpired:child.kill();child.wait()
            else:
                try:
                    if child.poll() is None:
                        try:child.terminate();child.wait(timeout=10)
                        except BaseException as error:
                            stop.teardown_error(error,'host-child.stop:'+name)
                            child.kill();child.wait(timeout=5)
                except BaseException as error:stop.teardown_error(error,'host-child:'+name)
            cleanup.append({'name':name,'pid':child.pid,'exit_code':child.returncode,'proc_gone':not Path(f'/proc/{child.pid}').exists()})
        for stream in streams:
            try:stream.close()
            except BaseException as error:
                if stop is None:raise
                stop.teardown_error(error,'host-stream.close')
        try:record(output/'host-cleanup.json',cleanup)
        except BaseException as error:
            if stop is None:raise
            stop.teardown_error(error,'host-cleanup.receipt')
        if stop is not None:stop.host_cleanup_passed=all(row['proc_gone'] for row in cleanup)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);sub=parser.add_subparsers(dest='mode',required=True)
    p=sub.add_parser('inspect');p.add_argument('--assets',type=Path,required=True);p.add_argument('--output',type=Path,required=True)
    p.add_argument('--candidate');p.add_argument('--trial-store',type=Path)
    p=sub.add_parser('build');p.add_argument('--assets',type=Path,required=True);p.add_argument('--output',type=Path,required=True)
    p.add_argument('--candidate');p.add_argument('--trial-store',type=Path)
    p=sub.add_parser('runtime');p.add_argument('--output',type=Path,required=True)
    p=sub.add_parser('run');p.add_argument('--image',type=Path,required=True);p.add_argument('--backend',type=Path,required=True);p.add_argument('--runtime',type=Path,required=True);p.add_argument('--output',type=Path,required=True)
    p.add_argument('--cpus',type=int,choices=(1,4),default=4)
    p.add_argument('--stages',help='affected subset; initial and cleanup always run')
    p.add_argument('--strict-stop-plan',type=Path);p.add_argument('--strict-stop-plan-sha256')
    args=parser.parse_args()
    if args.mode=='inspect':
        result=inspect(args.assets,candidate=args.candidate,trial_store=args.trial_store)
        out=ignored(args.output);out.parent.mkdir(parents=True,exist_ok=True);record(out,result)
    elif args.mode=='build':build(args.assets,args.output,candidate=args.candidate,trial_store=args.trial_store)
    elif args.mode=='runtime':freeze_runtime(args.output)
    else:
        result=run_flow(args.image,args.backend,args.runtime,args.output,strict_stop_plan=args.strict_stop_plan,strict_stop_plan_sha256=args.strict_stop_plan_sha256,cpus=args.cpus,stages=args.stages)
        print(json.dumps(result,indent=2))
        sys.exit(0 if all(row['status']=='passed' for row in result['stages']) else 1)
