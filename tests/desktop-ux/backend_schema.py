#!/usr/bin/env python3
"""Owned host-only POST/poll schema probe; not native clipboard acceptance."""
import argparse
import errno
import hashlib
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import time
import urllib.error
import urllib.request
import closed_frontend as closed


def write(path,value):
    path.write_text(json.dumps(value,indent=2,sort_keys=True)+'\n')


def port_rows(text,port):
    rows=[]
    for line in text.splitlines()[1:]:
        fields=line.split()
        if len(fields)>3 and int(fields[1].rsplit(':',1)[1],16)==port:
            rows.append({'state':fields[3],'raw':line})
    return rows


def cleanup_valid(*,reaped,proc_gone,rows,bind_error):
    # TIME_WAIT is a kernel TCP lifetime after the owned server has exited.
    # A live PID/listener or any unexplained bind failure is still a failure.
    if not reaped or not proc_gone or any(row['state']!='06' for row in rows):return False
    return bind_error is None or (bind_error==errno.EADDRINUSE and bool(rows))


class Exchanges:
    def __init__(self,output,port):
        self.output=output;self.port=port;self.sequence=0
        output.mkdir()
    def request(self,method,path,data=None):
        self.sequence+=1
        payload=None if data is None else json.dumps(data).encode()
        row={'method':method,'path':path,'request_body_hex':None if payload is None else payload.hex(),
             'request_sha256':None if payload is None else hashlib.sha256(payload).hexdigest(),
             'started_ns':time.monotonic_ns()}
        body=None
        try:
            request=urllib.request.Request(f'http://127.0.0.1:{self.port}'+path,data=payload,method=method,headers={'Content-Type':'application/json'})
            try:
                response=urllib.request.urlopen(request,timeout=3)
            except urllib.error.HTTPError as error:response=error
            with response:
                row['status']=response.status;row['headers']=dict(response.headers)
                body=response.read()
            row['response_body_hex']=body.hex();row['response_sha256']=hashlib.sha256(body).hexdigest()
            if row['status']!=200:raise ValueError('unexpected HTTP status')
            return json.loads(body)
        except Exception as error:
            row['exception']=repr(error);raise
        finally:
            row['finished_ns']=time.monotonic_ns()
            path=self.output/f'{self.sequence:03}.json'
            write(path,row)
            # Each exchange is persisted and hashed before any later request or
            # cleanup gate can fail. Preserve errors as well as successful IO.
            path.with_suffix('.sha256').write_text(closed.digest(path)+'\n')


def run(backend,frontend,provenance,pin,count,output):
    output=Path(output).resolve()
    with socket.socket() as listener:
        listener.bind(('127.0.0.1',0));port=listener.getsockname()[1]
    closed.prepare(backend,frontend,provenance,pin,count,output,port)
    exchanges=Exchanges(output/'http',port)
    process=None
    result={'passed':False,'guest':False,'native_bridge_called':False,'native_completion_qualified':False,
            'scope':'actual copied backend POST/poll schema only; native read/complete requires guest',
            'port':port,'backend_sha256':closed.digest(output/'backend'),
            'driver_sha256':closed.digest(__file__)}
    try:
        with (output/'backend.log').open('wb') as log:
            process=subprocess.Popen([str(output/'backend'),'--production','--config-path',str(output/'config.json')],cwd=output,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
        result['owned_pid']=process.pid;deadline=time.monotonic()+10
        while True:
            try:exchanges.request('GET','/api/config');break
            except (OSError,urllib.error.URLError):
                if process.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned backend startup failed')
                time.sleep(.05)
        for operation,source,destination in [('copy','Source','CopyTarget'),('move','CopyTarget/Source','MoveTarget')]:
            reply=exchanges.request('POST','/api/file-jobs',{'operation':operation,'paths':[source],'destination':destination})
            if not isinstance(reply.get('id'),str) or not reply['id']:raise ValueError('job id schema differs')
            from urllib.parse import quote
            deadline=time.monotonic()+10
            while True:
                job=exchanges.request('GET','/api/file-jobs/'+quote(reply['id'],safe=''))
                if not (isinstance(job.get('status'),str) and type(job.get('completed')) is int and type(job.get('skipped')) is int and isinstance(job.get('errors'),list)):
                    raise ValueError('adapter job response schema differs')
                if job['status'] not in ('queued','running','conflict'):break
                if time.monotonic()>deadline:raise RuntimeError('owned job timeout')
                time.sleep(.05)
            if job['status']!='completed' or job['skipped']!=0 or job['errors']:raise ValueError('job failed')
        library=output/'library';payload=(library/'Source/payload.txt').read_bytes()
        if (library/'MoveTarget/Source/payload.txt').read_bytes()!=payload or (library/'CopyTarget/Source/payload.txt').exists():raise ValueError('copy/move bytes differ')
        result.update(schema_passed=True,payload_sha256=hashlib.sha256(payload).hexdigest())
    except Exception as error:result['error']=repr(error)
    finally:
        cleanup={'reaped':False,'proc_gone':False,'rows':[],'bind_error':None}
        try:
            if process:
                if process.poll() is None:
                    os.killpg(process.pid,signal.SIGTERM)
                    try:process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        cleanup['forced_kill']=True;os.killpg(process.pid,signal.SIGKILL);process.wait(timeout=3)
                cleanup.update(exit=process.returncode,reaped=process.poll() is not None,proc_gone=not Path(f'/proc/{process.pid}').exists())
            for name in ('tcp','tcp6'):cleanup['rows'].extend(port_rows(Path('/proc/net',name).read_text(),port))
            try:
                with socket.socket() as listener:listener.bind(('127.0.0.1',port))
            except OSError as error:cleanup['bind_error']=error.errno
            cleanup['valid']=cleanup_valid(**{key:cleanup[key] for key in ('reaped','proc_gone','rows','bind_error')}) and not cleanup.get('forced_kill',False)
        except Exception as error:cleanup.update(valid=False,error=repr(error))
        # Always retain cleanup and exchanges, including a failed bind gate.
        result.update(cleanup=cleanup,passed=bool(result.get('schema_passed')) and cleanup.get('valid',False),exchanges=exchanges.sequence)
        write(output/'result.json',result)
    return result


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for name in ('backend','frontend','provenance','output'):p.add_argument('--'+name,type=Path,required=True)
    p.add_argument('--provenance-sha256',required=True);p.add_argument('--asset-count',type=int,required=True)
    a=p.parse_args();result=run(a.backend,a.frontend,a.provenance,a.provenance_sha256,a.asset_count,a.output)
    print(json.dumps(result));raise SystemExit(0 if result['passed'] else 1)
