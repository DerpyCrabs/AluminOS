"""Explicit HOST-only stop authority. No environment selection or QMP connection."""
from functools import wraps
import hashlib
import json
from pathlib import Path
import re
import time

STAGES=('initial','launcher','browse','geometry','png','text','audio','clipboard','browser','google','cleanup')
SOURCE_NAMES=('arm.py','flow.py','strict_stop.py','oracle.py','display.py','metrics.py',
              'listing_ready.py','clipboard_completion.py','fixture_admission.py','audio_prefix.py')
ROOT_SOURCES=('tests/desktop-media/image_oracle.py','tests/desktop-media/prepare_media.py',
              'tests/desktop-media/audio_oracle.py','xtask/https_fixture.py')

def digest(path):
    with Path(path).open('rb') as stream:return hashlib.file_digest(stream,'sha256').hexdigest()

def admit(path,expected,invocation,source_dir):
    """Closed sealed metadata and actual input hashes, before creating children.

    The future prepared plan must additionally pin its fixture receipt, fresh
    TLS/FAT closure and native/client manifests in files. This does not replace
    their independent semantic admission or release review.
    """
    if path is None and expected is None:return StopState()
    if path is None or not isinstance(expected,str) or not re.fullmatch('[0-9a-f]{64}',expected):
        raise ValueError('strict plan and exact SHA-256 required together')
    path=Path(path)
    if path.is_symlink() or not path.is_file():raise ValueError('regular strict plan required')
    raw=path.read_bytes()
    if hashlib.sha256(raw).hexdigest()!=expected:raise ValueError('strict plan hash mismatch')
    def unique(pairs):
        result={}
        for key,value in pairs:
            if key in result:raise ValueError('duplicate strict metadata key')
            result[key]=value
        return result
    plan=json.loads(raw,object_pairs_hook=unique)
    if set(plan)!= {'schema','kind','strict_stop','required_stages','invocation','files'}:
        raise ValueError('closed strict metadata required')
    if type(plan['schema']) is not int or plan['schema']!=1 or plan['kind']!='standalone-reserve-functional' or plan['strict_stop'] is not True:
        raise ValueError('explicit standalone strict contract required')
    if plan['required_stages']!=list(STAGES) or plan['invocation']!=invocation:
        raise ValueError('strict stages/invocation mismatch')
    required={str(Path(source_dir).resolve()/name) for name in SOURCE_NAMES}
    required.update(str(Path(source_dir).resolve().parents[1]/name) for name in ROOT_SOURCES)
    required.update(str(Path(invocation[key]).resolve()/leaf) for key,leaf in
                    (('backend','inputs.json'),('runtime','manifest.json')))
    required.add(str(Path(invocation['image']).resolve()))
    rows=plan['files']
    if not isinstance(rows,list) or not rows:raise ValueError('strict input closure required')
    seen=set()
    for row in rows:
        if not isinstance(row,dict) or set(row)!= {'path','sha256'}:raise ValueError('invalid strict file entry')
        name=row['path'];checksum=row['sha256']
        if not isinstance(name,str) or not Path(name).is_absolute() or str(Path(name).resolve())!=name or name in seen:
            raise ValueError('unique canonical strict paths required')
        p=Path(name)
        if p.is_symlink() or not p.is_file() or not isinstance(checksum,str) or not re.fullmatch('[0-9a-f]{64}',checksum) or digest(p)!=checksum:
            raise ValueError('strict input changed: '+name)
        seen.add(name)
    if not required<=seen:raise ValueError('missing strict source/input pins')
    return StopState(enabled=True,admission={'path':str(path.resolve()),'sha256':expected})

class Stopped(RuntimeError):pass

class StopState:
    def __init__(self,enabled=False,admission=None):
        self.enabled=enabled;self.admission=admission;self.primary=None
        self.diagnostic_attempted=False;self.diagnostic=None;self.teardown_errors=[]
        self.stages={}
        self.session_cleanup_passed=None;self.host_cleanup_passed=None
    @property
    def stopped(self):return self.enabled and self.primary is not None
    def fail(self,error,where):
        if self.enabled and self.primary is None:
            self.primary={'where':where,'error':f'{type(error).__name__}: {error}','observed_ns':time.monotonic_ns()}
    def input_allowed(self):
        if self.stopped:raise Stopped('physical input blocked after '+self.primary['where'])
    def teardown_error(self,error,where):
        self.teardown_errors.append({'where':where,'error':f'{type(error).__name__}: {error}'})
    def diagnose_once(self,callback):
        if not self.stopped or self.diagnostic_attempted:return
        self.diagnostic_attempted=True  # BEFORE callback, including reentrant/failing callbacks.
        self.diagnostic={'started_ns':time.monotonic_ns()}
        try:self.diagnostic['result']=callback()
        except BaseException as error:self.diagnostic['error']=f'{type(error).__name__}: {error}'
        finally:self.diagnostic['finished_ns']=time.monotonic_ns()
    def receipt(self):
        stages_passed=all(self.stages.get(name,{}).get('status')=='passed' for name in STAGES) and not self.stopped
        return {'enabled':self.enabled,'admission':self.admission,'primary':self.primary,
                'diagnostic_attempted':self.diagnostic_attempted,'diagnostic':self.diagnostic,
                'teardown_errors':self.teardown_errors,
                'required_stages':[dict(stage=name,**self.stages.get(name,{'status':'blocked','invoked':False})) for name in STAGES],
                'all_required_passed':stages_passed,
                'session_cleanup_passed':self.session_cleanup_passed,'host_cleanup_passed':self.host_cleanup_passed,
                'whole_gate_passed':stages_passed and self.session_cleanup_passed is True and self.host_cleanup_passed is True and not self.teardown_errors}

def fail(owner,error,where):
    state=getattr(owner,'stop',None)
    if state is not None:state.fail(error,where)

def stopped(owner):
    state=getattr(owner,'stop',None)
    return state is not None and state.stopped

def terminal(function):
    @wraps(function)
    def wrapped(self,*args,**kwargs):
        try:return function(self,*args,**kwargs)
        except BaseException as error:
            fail(self,error,function.__name__);raise
    return wrapped
