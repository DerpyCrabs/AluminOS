"""Observe exactly the bytes parsed by the existing live-WAV oracle.

Classifications are diagnostic only. No retry, parser replacement, readiness
decision, producer flush, waveform threshold or guest operation belongs here.
"""
import hashlib
import json
import os
from pathlib import Path
import stat
import time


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
