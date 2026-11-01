"""Exact live-WAV observations and typed baseline/new-PCM accounting.

Diagnostic labels do not qualify playback. The existing parser and complete
waveform checks remain authoritative; no producer control or mode selector.
"""
import hashlib
import json
import os
from pathlib import Path
import stat
import time
from dataclasses import dataclass,field


@dataclass(frozen=True)
class PCMFormat:
    rate:int
    channels:int
    sample_bits:int
    block_align:int

    @classmethod
    def parsed(cls,info):return cls(*(info[k] for k in ('rate','channels','sample_bits','block_align')))


# Exactly the existing complete-waveform qualifier's format, not a selector.
QUALIFIED_PCM=PCMFormat(44100,2,16,4)


@dataclass(frozen=True)
class KnownPCM:
    format:PCMFormat
    frames:int
    data_offset:int
    snapshot:bytes=field(repr=False)
    receipt:str

    def summary(self):
        return {'state':'known-pcm','frames':self.frames,'format':dict(self.format.__dict__),
                'observed_extent_bytes':len(self.snapshot),'snapshot_sha256':hashlib.sha256(self.snapshot).hexdigest(),'receipt':self.receipt}


@dataclass(frozen=True)
class Unknown:
    reason:str
    snapshot:bytes|None=field(repr=False)
    receipt:str

    def summary(self):
        return {'state':'unknown','frames':None,'format':None,'reason':self.reason,
                'observed_extent_bytes':None if self.snapshot is None else len(self.snapshot),
                'snapshot_sha256':None if self.snapshot is None else hashlib.sha256(self.snapshot).hexdigest(),'receipt':self.receipt}


class AudioContractError(RuntimeError):pass


def baseline(source,output,parser):
    """Pre-action observation: only a successful parse measures frame count.

    Expected parser rejection is Unknown, never measured zero. I/O/evidence
    errors and unexpected parser exceptions remain failures. No producer reread.
    """
    captured=None;rejection=None
    def parse(data):
        nonlocal captured,rejection
        captured=data
        try:return parser(data)
        except ValueError as error:rejection=error;raise
    try:observation=observe(source,output,parse)
    except ValueError as error:
        if error is not rejection:raise
        # A complete evidence receipt is required before allowing Unknown.
        receipt=Path(output)/'receipt.json';json.loads(receipt.read_text())
        return Unknown(str(error),captured,str(receipt))
    receipt=Path(output)/'receipt.json';recorded=json.loads(receipt.read_text())
    if observation is None:return Unknown(recorded['classification'],None,str(receipt))
    data,info=observation
    return KnownPCM(PCMFormat.parsed(info),info['observed_frames'],info['data_offset'],data,str(receipt))


@dataclass(frozen=True)
class PCMProgress:
    format:PCMFormat
    fence:int
    payload:bytes=field(repr=False)
    baseline_state:str

    @property
    def frames(self):return len(self.payload)//self.format.block_align

    def summary(self):
        return {'baseline_state':self.baseline_state,'new_payload_start':self.fence,
                'new_payload_bytes':len(self.payload),'new_frames':self.frames,
                'payload_sha256':hashlib.sha256(self.payload).hexdigest()}


class LivePCMContract:
    """Existing audio action: qualify only newly observable PCM after baseline.

    This internal contract is not an optional mode. Unknown uses a conservative
    raw-byte extent fence; it never invents a baseline frame count. Known PCM
    also requires its previous payload to remain an unchanged prefix.
    """
    def __init__(self,initial):
        if not isinstance(initial,(KnownPCM,Unknown)):raise TypeError('typed audio baseline required')
        if isinstance(initial,KnownPCM) and initial.format!=QUALIFIED_PCM:
            raise AudioContractError('audio baseline format differs from existing waveform qualifier')
        self.initial=initial

    def progress(self,data,info):
        format=PCMFormat.parsed(info)
        if format!=QUALIFIED_PCM:raise AudioContractError('audio output PCM format changed or unsupported')
        offset=info['data_offset'];align=format.block_align
        if isinstance(self.initial,KnownPCM):
            old=self.initial.snapshot[self.initial.data_offset:]
            if data[offset:offset+len(old)]!=old:raise AudioContractError('preexisting PCM payload changed or truncated')
            fence=offset+len(old);state='known-pcm'
        else:
            # Byte extent is observed evidence, NOT a measured frame baseline.
            if self.initial.snapshot is None:fence=offset
            else:fence=offset+(max(0,len(self.initial.snapshot)-offset)+align-1)//align*align
            state='unknown'
        if len(data)<fence:raise AudioContractError('audio capture shrank below pre-action extent')
        payload=data[fence:]
        if len(payload)%align:raise AudioContractError('new PCM payload is not frame aligned')
        return PCMProgress(format,fence,payload,state)


def metadata(operation):
    try:
        info=operation()
        return {'device':info.st_dev,'inode':info.st_ino,'size':info.st_size,
                'mode':stat.S_IMODE(info.st_mode),'file_type':stat.S_IFMT(info.st_mode),
                'links':info.st_nlink,'mtime_ns':info.st_mtime_ns,'ctime_ns':info.st_ctime_ns}
    except OSError as error:return {'error':f'{type(error).__name__}: {error}','errno':error.errno}


def record(path,value):
    with path.open('x') as stream:stream.write(json.dumps(value,sort_keys=True,indent=2)+'\n')
    path.chmod(0o444)


def classification(data,parsed,error):
    if not data:return 'zero-length'
    if data[:min(4,len(data))]!=b'RIFF'[:min(4,len(data))]:return 'malformed-header'
    if len(data)<12:
        if len(data)>8 and not b'WAVE'.startswith(data[8:]):return 'malformed-header'
        return 'incomplete-header'
    if data[8:12]!=b'WAVE':return 'malformed-header'
    if error is not None:
        if str(error) in ('incomplete WAV format','WAV data not yet available','partial PCM frame'):
            return 'incomplete-chunks-or-frame'
        return 'malformed-or-unsupported-pcm' if isinstance(error,ValueError) else 'parser-exception'
    return 'valid-zero-frames' if parsed['observed_frames']==0 else 'valid-pcm-frames'


def observe(source,output,parser,clock=time.monotonic_ns):
    """Return (immutable bytes, original parser result), or None for !is_file.

    The old is_file guard is preserved. An eligible source is opened/read ONCE;
    descriptor stats describe that read even if the producer replaces its path.
    Raw bytes and before-parse receipt are closed before invoking the parser.
    Final receipt is written on success, parse failure, read failure or absence.
    """
    source=Path(source);output=Path(output);output.mkdir(parents=True,exist_ok=False)
    result={'schema':1,'source':str(source),'started_ns':clock(),'clock':'HOST monotonic_ns',
            'path_before':metadata(source.stat),'snapshot':None,'parse':{'attempted':False},
            'classification':None,'diagnostic_only':True}
    primary=None
    try:
        if not source.is_file():
            result['classification']='missing-file' if result['path_before'].get('errno') in (2,20) else 'not-regular-file'
            return None
        result['read_start_ns']=clock()
        with source.open('rb') as stream:
            result['fd_before']=metadata(lambda:os.fstat(stream.fileno()))
            data=stream.read()  # This exact immutable object is also the parser input.
            result['fd_after']=metadata(lambda:os.fstat(stream.fileno()))
        result['read_end_ns']=clock();result['path_after_read']=metadata(source.stat)
        raw=output/'snapshot.bin'
        with raw.open('xb') as stream:stream.write(data)
        raw.chmod(0o444)
        result['snapshot']={'path':str(raw),'sha256':hashlib.sha256(data).hexdigest(),'length':len(data)}
        result['classification']='captured-not-parsed'
        record(output/'before-parse.json',result)
        result['parse']={'attempted':True,'started_ns':clock()}
        try:parsed=parser(data)
        except BaseException as error:
            result['parse'].update(exception={'type':type(error).__name__,'message':str(error)},finished_ns=clock())
            result['classification']=classification(data,None,error)
            raise
        else:
            result['parse'].update(result=parsed,finished_ns=clock())
            result['classification']=classification(data,parsed,None)
            return data,parsed
    except BaseException as error:
        primary=error
        if result['classification'] is None:result['classification']='read-or-evidence-error'
        result['exception']={'type':type(error).__name__,'message':str(error)}
        raise
    finally:
        result['path_after']=metadata(source.stat);result['finished_ns']=clock()
        try:record(output/'receipt.json',result)
        except BaseException as evidence_error:
            if primary is None:raise
            primary.add_note('Audio snapshot receipt error: '+repr(evidence_error))
