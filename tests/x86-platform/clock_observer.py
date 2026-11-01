"""Continuous owned serial observations and exact prebuilt Rust clock qualification."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import ssl
import stat
import subprocess
import threading
import time

ROOT=Path(__file__).resolve().parents[2]
PREFIX=b'AluminOS-kvm-wall-clock '
LIMIT=2_000_000_000
MAX_READ=65536

def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def tool_sources(root=ROOT):
    paths=[root/'Cargo.lock',root/'Cargo.toml',root/'xtask/Cargo.toml',*sorted((root/'xtask/src').rglob('*.rs'))]
    import re
    included=[]
    for source in paths:
        if source.suffix=='.rs':
            for name in re.findall(r'include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)',source.read_text()):
                path=(source.parent/name).resolve(strict=True)
                if not path.is_relative_to(root):raise ValueError('validator include escaped source root')
                included.append(path)
    for name in ('xtask/build.rs','.cargo/config.toml'):
        if (root/name).is_file():included.append(root/name)
    return {str(p.relative_to(root)):sha(p) for p in sorted(set(paths+included))}
def verify_tool(root=ROOT):
    base=root/'target/kvm-clock-validator';manifest=json.loads((base/'manifest.json').read_text())
    if manifest['sources']!=tool_sources(root) or manifest['binary_sha256']!=sha(base/'xtask') or (base/'xtask').is_symlink():raise ValueError('prebuilt clock validator/source proof differs; prepare before guest')
    return base/'xtask',manifest

class ObservationError(ValueError):pass
class Collector:
    def __init__(self):
        self.offset=0;self.pending=b'';self.line_begin=0;self.line_before=None;self.line_mono=None;self.previous=None;self.records=[];self.identity=None;self.producer=None;self.poll=0;self.lower_poll=0
    def bind(self,identity):
        if self.producer is not None and self.producer!=identity:raise ObservationError('serial producer changed')
        self.producer=identity
    def feed(self,chunk,before,after,mono_before,mono_after,identity,size):
        if self.identity is None:
            if size or chunk:raise ObservationError('serial observer must first see empty log')
            self.identity=identity
        if identity!=self.identity:raise ObservationError('serial inode/device changed')
        if size<self.offset:raise ObservationError('serial truncated')
        if len(chunk)>MAX_READ or size-self.offset>MAX_READ:raise ObservationError('serial backlog exceeds one bounded read')
        if after<before or mono_after<mono_before or mono_after-mono_before>LIMIT:raise ObservationError('invalid serial read bracket')
        if self.previous:
            wall,mono=self.previous
            if mono_after-mono>LIMIT or before<wall or abs((after-wall)-(mono_after-mono))>LIMIT:raise ObservationError('serial polling gap or host clock discontinuity')
            lower,lower_mono=wall,mono
        else:lower,lower_mono=before,mono_before
        start=self.offset;self.offset+=len(chunk)
        for part in chunk.splitlines(keepends=True):
            if not self.pending:self.line_begin=start;self.line_before=lower;self.line_mono=lower_mono;self.lower_poll=max(0,self.poll-1)
            self.pending+=part;start+=len(part)
            if mono_after-self.line_mono>LIMIT:raise ObservationError('partial serial line exceeded bounded observation')
            if part.endswith(b'\n'):
                line=self.pending.rstrip(b'\r\n')
                if line.startswith(PREFIX):
                    if after-self.line_before>LIMIT:raise ObservationError('clock line host bracket exceeded2s')
                    self.records.append(dict(lower_poll=self.lower_poll,upper_poll=self.poll,begin=self.line_begin,end=start,before_ns=self.line_before,after_ns=after,mono_before_ns=self.line_mono,mono_after_ns=mono_after,line=line.decode('ascii')))
                self.pending=b''
        if self.pending and mono_after-self.line_mono>LIMIT:raise ObservationError('partial serial line gap')
        self.previous=(before,mono_before);self.poll+=1
    def finish(self):
        if self.pending and (self.pending.startswith(PREFIX) or PREFIX.startswith(self.pending)):raise ObservationError('unfinished clock line cannot be qualified')
        return self.records

def producer_identity(pid,path):
    raw=Path(f'/proc/{pid}/stat').read_text();start=raw[raw.rindex(')')+2:].split()[19]
    output=os.stat(f'/proc/{pid}/fd/1');actual=os.stat(path)
    if (output.st_dev,output.st_ino)!=(actual.st_dev,actual.st_ino):raise ObservationError('producer stdout no longer owns serial file')
    exe=os.stat(f'/proc/{pid}/exe');command=Path(f'/proc/{pid}/cmdline').read_bytes()
    return [pid,start,actual.st_dev,actual.st_ino,exe.st_dev,exe.st_ino,hashlib.sha256(command).hexdigest()]

class SerialObserver:
    def __init__(self,path,out):
        self.path=Path(path);self.out=Path(out);self.collector=Collector();self.stop_event=threading.Event();self.ready=threading.Event();self.bound_event=threading.Event();self.error=None;self.pid=None;self.bound=None;self.thread=None
    def start(self):
        if self.path.exists() or self.path.is_symlink():raise ObservationError('observer must start before log creation')
        self.thread=threading.Thread(target=self._observe,name='owned-serial-clock',daemon=True);self.thread.start()
    def _observe(self):
        try:
            with (self.out/'clock-reads.jsonl').open('x')as journal:
                handle=None;closing_polls=0
                try:
                    while True:
                        if handle is None:
                            if self.stop_event.is_set():break
                            try:handle=self.path.open('rb',buffering=0)
                            except FileNotFoundError:self.stop_event.wait(.01);continue
                        if self.ready.is_set() and self.pid is None:
                            if self.stop_event.is_set():break
                            if not self.bound_event.wait(.01):continue
                        m0=time.monotonic_ns();w0=time.time_ns();info=os.fstat(handle.fileno());named=os.lstat(self.path)
                        if not stat.S_ISREG(info.st_mode) or not stat.S_ISREG(named.st_mode) or (info.st_dev,info.st_ino)!=(named.st_dev,named.st_ino):raise ObservationError('serial producer file replaced')
                        if self.pid is not None and producer_identity(self.pid,self.path)!=self.bound:raise ObservationError('serial producer identity changed')
                        chunk=os.pread(handle.fileno(),MAX_READ+1,self.collector.offset)
                        w1=time.time_ns();m1=time.monotonic_ns();begin=self.collector.offset
                        row=dict(begin=begin,end=begin+len(chunk),before_ns=w0,after_ns=w1,mono_before_ns=m0,mono_after_ns=m1,size=info.st_size,identity=[info.st_dev,info.st_ino],producer=self.bound,sha256=hashlib.sha256(chunk).hexdigest())
                        journal.write(json.dumps(row)+'\n');journal.flush()
                        self.collector.feed(chunk,w0,w1,m0,m1,tuple(row['identity']),info.st_size)
                        self.ready.set()
                        if self.stop_event.is_set():
                            closing_polls+=1
                            if closing_polls>=2:break
                        self.stop_event.wait(.05) if not self.stop_event.is_set() else time.sleep(.05)
                    self.collector.finish()
                finally:
                    if handle is not None:handle.close()
        except Exception as error:self.error=repr(error);self.ready.set()
    def wait_ready(self):
        if not self.ready.wait(2) or self.error:raise ObservationError(self.error or 'empty serial observer handshake timeout')
    def bind(self,pid):
        self.bound=producer_identity(pid,self.path);self.collector.bind(self.bound);self.pid=pid;self.bound_event.set()
    def stop(self):
        self.stop_event.set()
        if self.thread:self.thread.join(3)
        if self.thread and self.thread.is_alive():self.error=self.error or 'serial observer stop exceeded bound'
        result=dict(error=self.error,offset=self.collector.offset,records=self.collector.records)
        (self.out/'clock-observations.json').write_text(json.dumps(result,indent=2)+'\n')
        return result

class ClockGate:
    def __init__(self,out,args):
        self.out=Path(out);self.args=args;self.prepared=json.loads((self.out/'kvm-inputs.json').read_text());self.tool,self.tool_proof=verify_tool()
        self.observer=SerialObserver(self.out/'serial.log',self.out)
        self.finished=False;self.fresh=self.prepared['clock_policy']['kind']=='fresh-kvm-pairing-v1'
    def start(self):
        self._invoke('initial-admission',[])
        if self.fresh:self.observer.start()
    def ready(self):
        if self.fresh:self.observer.wait_ready()
    def bind(self,pid):
        actual=Path(f'/proc/{pid}/cmdline').read_bytes().rstrip(b'\0').split(b'\0')
        if actual!=[os.fsencode(arg) for arg in self.args]:raise ObservationError('owned runtime argv differs from actual producer')
        if self.fresh:self.observer.bind(pid)
    def qualify(self):
        # Reauthenticate the image/source/feature selection, never ambient env.
        import importlib.util
        spec=importlib.util.spec_from_file_location('clock_gate_image',ROOT/'tests/x86-platform/kvm_modes.py');mode=importlib.util.module_from_spec(spec);spec.loader.exec_module(mode)
        image=Path(self.prepared['image_root']);mode.verify_image(image)
        if mode.sha(image/'image.json')!=self.prepared['image_manifest_sha256'] or mode.clock_policy.select(image)!=self.prepared['clock_policy']:raise ObservationError('prepared image clock policy changed')
        bundle=Path(self.prepared['loader_prefix'][0]).parents[1]
        if mode.sha(bundle/'manifest.json')!=self.prepared['bundle_manifest_sha256']:raise ObservationError('runtime bundle proof changed')
        mode.x86.command_prefix(bundle) # Complete loader/library/firmware closure again.
        # Keep observing through image/runtime hashing. The final Rust gate
        # requires the retained read history to reach the qualification window.
        observed=self.observer.stop() if self.fresh else dict(error=None,records=[]);self.finished=True
        if observed['error']:raise ObservationError(observed['error'])
        serial=(self.out/'serial.log').read_bytes()
        for row in observed['records']:
            if serial[row['begin']:row['end']].rstrip(b'\r\n').decode('ascii')!=row['line']:raise ObservationError('observed serial prefix/offset changed')
        reads=[json.loads(line) for line in (self.out/'clock-reads.jsonl').read_text().splitlines()] if self.fresh else []
        for row in reads:
            if hashlib.sha256(serial[row['begin']:row['end']]).hexdigest()!=row['sha256']:raise ObservationError('serial read bytes changed')
        self._invoke('final',observed['records'],reads)
    def _invoke(self,phase,observations,reads=None):
        certs=[]
        for name in ('server.pem','ca.pem'):
            value=ssl._ssl._test_decode_cert(str(self.out/'https'/name));certs.append([int(ssl.cert_time_to_seconds(value['notBefore'])),int(ssl.cert_time_to_seconds(value['notAfter']))])
        end_mono=time.monotonic_ns();end_real=time.time_ns();clock=self.prepared['clock']
        prefix=self.prepared['loader_prefix']
        if self.args[:len(prefix)]!=prefix:raise ObservationError('actual runtime loader differs')
        payload=dict(phase=phase,policy=self.prepared['clock_policy']['kind'],start_ns=clock['stamp_realtime_ns'],finish_ns=end_real,elapsed_ns=end_mono-clock['stamp_monotonic_ns'],dates=certs,argv=self.args[len(prefix):],bundle=self.prepared['bundle_manifest_sha256'],observations=observations,reads=reads or [])
        path=self.out/('clock-'+phase+'-input.json');path.write_text(json.dumps(payload,indent=2)+'\n')
        (self.out/'executed-clock-validator.json').write_text(json.dumps(self.tool_proof,indent=2)+'\n')
        if verify_tool()[1]!=self.tool_proof:raise ObservationError('validator changed during guest')
        with(self.out/('clock-'+phase+'.log')).open('wb')as log:
            result=subprocess.run([str(self.tool),'verify-clock-evidence',str(path)],stdout=log,stderr=subprocess.STDOUT,env={'PATH':'/usr/bin:/bin','LC_ALL':'C'},timeout=10)
        if result.returncode:raise ObservationError('Rust clock qualification rejected; retained input/log')
    def close_quiet(self):
        try:return self.observer.stop() if self.fresh and not self.finished else dict(error=self.observer.error if self.fresh else None)
        except Exception as error:return dict(error=repr(error))

def quit_and_reap(qualify,send,reap,out):
    """Qualification never gates the actual owned quit/reap; retain both errors."""
    errors={};reply=None;interrupted=None
    try:qualify()
    except BaseException as error:
        errors['qualification']=repr(error)
        if isinstance(error,(KeyboardInterrupt,SystemExit)):interrupted=error
    try:reply=send()
    except BaseException as error:
        errors['qmp_quit']=repr(error)
        if isinstance(error,(KeyboardInterrupt,SystemExit)) and interrupted is None:interrupted=error
    try:
        code=reap()
        if code!=0:errors['reap']=f'exit={code}'
    except BaseException as error:
        errors['reap']=repr(error)
        if isinstance(error,(KeyboardInterrupt,SystemExit)) and interrupted is None:interrupted=error
    Path(out).write_text(json.dumps(dict(errors=errors,qualified=not errors),indent=2)+'\n')
    if interrupted is not None:raise interrupted
    if errors:raise ObservationError('clock/quit/reap failed: '+json.dumps(errors))
    return reply


def close_owned(process,fixture,gate,out,active_failure):
    report={'errors':{}}
    if gate is not None:
        try:
            report['observer']=gate.close_quiet()
            if report['observer'].get('error'):report['errors']['observer']=report['observer']['error']
        except Exception as error:report['errors']['observer']=repr(error)
    for name,child in [('qemu',process),('fixture',fixture)]:
        if child is None:continue
        try:
            if child.poll() is None:
                if name=='qemu':child.kill()
                else:child.terminate()
            report[name+'_exit']=child.wait(timeout=5)
        except Exception as error:report['errors'][name]=repr(error)
    try:Path(out).write_text(json.dumps(report,indent=2)+'\n')
    except Exception as error:report['errors']['report']=repr(error)
    if report['errors'] and not active_failure:raise ObservationError('owned cleanup failed: '+json.dumps(report))
    return report
