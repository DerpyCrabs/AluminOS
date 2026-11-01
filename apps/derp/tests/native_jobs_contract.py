#!/usr/bin/env python3
"""Compare actual native job receipts to a fresh owned copied server instance."""
import argparse,hashlib,json,os,shutil,signal,socket,subprocess,time,urllib.error,urllib.request
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser();parser.add_argument('output',type=Path);parser.add_argument('--backend',type=Path,required=True);parser.add_argument('--frontend',type=Path,required=True);parser.add_argument('--native',type=Path,required=True);a=parser.parse_args()
    out=a.output.resolve();backend=a.backend.resolve();frontend=a.frontend.resolve();native=a.native.resolve()
    if os.uname().machine!='aarch64' or out.exists() or not out.is_relative_to(ROOT/'artifacts'):raise ValueError('fresh owned allocated ARM artifacts required')
    if not all(p.is_relative_to(ROOT/'artifacts') for p in (backend,frontend,native)):raise ValueError('checkout-owned authenticated copies required')
    if any(p.is_symlink() for p in frontend.rglob('*')):raise ValueError('regular copied frontend required')
    if sha(backend)!='6d1a4cfad10a962d7ef45e7c57c679a9379e9318661a9661556f80ae2d510b1c':raise ValueError('wrong copied backend binary')
    expected=json.loads(native.read_text());out.mkdir(parents=True);shutil.copy2(native,out/'native-receipt.json');media=out/'media'
    for name in expected['directories']:
        path=Path(name)
        if path.is_absolute() or '..' in path.parts:raise ValueError('nonrelative fixture directory')
        (media/path).mkdir(parents=True,exist_ok=True)
    for file in expected['files']:
        path=Path(file['path'])
        if path.is_absolute() or '..' in path.parts:raise ValueError('nonrelative fixture file')
        (media/path).write_text(file['text'])
    binary=out/'derp-media-server';shutil.copy2(backend,binary);shutil.copytree(frontend,out/'dist/client')
    with socket.socket() as reservation:reservation.bind(('127.0.0.1',0));port=reservation.getsockname()[1]
    config={'port':port,'mediaDirs':[{'path':str(media),'name':'Native jobs contract','editableFolders':['Source','Copies','Moved','Failures']}],'dataPath':str(out/'state')}
    (out/'config.json').write_text(json.dumps(config,indent=2)+'\n')
    sources=['apps/derp/src/file_jobs.rs','apps/derp/src/native_backend.rs','services/filesystem/src/resource.rs','personality/derp-desktop/file_jobs.rs','personality/derp-desktop/file_transfer.rs','personality/derp-desktop/web_json.rs','personality/derp-desktop/web_route.rs','personality/derp-desktop/examples/file_jobs_contract.rs']
    (out/'manifest.json').write_text(json.dumps({'backend_sha256':sha(binary),'frontend':{str(p.relative_to(frontend)):sha(p) for p in sorted(frontend.rglob('*')) if p.is_file()},'native_receipt_sha256':sha(native),'driver_sha256':sha(__file__),'sources':{p:sha(ROOT/p) for p in sources},'config':config},indent=2)+'\n')
    responses=[];process=None;result={'passed':False,'guest':False,'full_parity':False,'logical_counters':[]}
    def request(method,path,data=None):
        req=urllib.request.Request(f'http://127.0.0.1:{port}'+path,data=None if data is None else json.dumps(data).encode(),method=method,headers={'Content-Type':'application/json'})
        try:
            with urllib.request.urlopen(req,timeout=5) as response:status=response.status;body=response.read()
        except urllib.error.HTTPError as error:status=error.code;body=error.read()
        responses.append({'method':method,'path':path,'input':data,'status':status,'body_hex':body.hex()});return status,json.loads(body)
    try:
        with (out/'backend.log').open('wb') as log:process=subprocess.Popen([str(binary),'--production','--config-path',str(out/'config.json')],cwd=out,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
        deadline=time.monotonic()+10
        while True:
            try:assert request('GET','/api/config')[0]==200;break
            except (OSError,urllib.error.URLError):
                if process.poll() is not None or time.monotonic()>deadline:raise RuntimeError('copied server not ready')
                time.sleep(.02)
        for case in expected['cases'][:2]:
            status,started=request('POST','/api/file-jobs',case['submit']);assert status==200 and isinstance(started['id'],str)
            deadline=time.monotonic()+10
            while True:
                status,progress=request('GET','/api/file-jobs/'+started['id']);assert status==200
                if progress['status'] not in ('queued','running'):break
                if time.monotonic()>deadline:raise RuntimeError('copied job did not complete')
                time.sleep(.01)
            for field in ('operation','status','total','completed','skipped','current','conflict','errors'):assert progress[field]==case['progress'][field],(field,progress,case)
            if progress['operation']=='copy':assert progress['bytes']==case['progress']['bytes']==16
            result['logical_counters'].append({'operation':progress['operation'],'native_committed_logical_bytes':case['progress']['bytes'],'copied_server_reported_bytes':progress['bytes']})
        for path,text in expected['bodies'].items():assert (media/path).read_bytes()==text.encode()
        assert not (media/'Copies/Source/note.txt').exists()
        assert (media/'Source/note.txt').read_bytes()==b'original'
        result['passed']=True;result['operations']=len(responses)
        result['move_counter_note']='Native counts committed logical bytes; copied host fast rename reports zero copied payload bytes. No exact move-counter parity claim.'
    except Exception as error:result['error']=repr(error);raise
    finally:
        if process and process.poll() is None:
            os.killpg(process.pid,signal.SIGTERM)
            try:process.wait(timeout=5)
            except subprocess.TimeoutExpired:os.killpg(process.pid,signal.SIGKILL);process.wait()
        result['owned_backend_exit']=None if process is None else process.returncode
        (out/'responses.json').write_text(json.dumps(responses,indent=2)+'\n');(out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
if __name__=='__main__':main()
