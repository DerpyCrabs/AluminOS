#!/usr/bin/env python3
"""Compare the native core receipt with actual copied server HTTP operations.

This owns its backend process, copied assets and writable fixture. It never
starts a VM, changes personal services or calls a host backend 'in-OS'.
"""
import argparse,hashlib,json,os,signal,shutil,socket,subprocess,time,urllib.error,urllib.request
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser();parser.add_argument('output',type=Path);parser.add_argument('--backend',type=Path,required=True);parser.add_argument('--frontend',type=Path,required=True);parser.add_argument('--native',type=Path,required=True);args=parser.parse_args()
    out=args.output.resolve();backend=args.backend.resolve();frontend=args.frontend.resolve();native=args.native.resolve()
    if os.uname().machine!='aarch64':raise ValueError('assigned ARM remote runner required')
    if not out.is_relative_to(ROOT/'artifacts') or out.exists():raise ValueError('fresh checkout-owned ignored artifacts output required')
    if not all(p.is_relative_to(ROOT/'artifacts') for p in (backend,frontend,native)):raise ValueError('owned copied input paths required')
    if any(p.is_symlink() for p in frontend.rglob('*')):raise ValueError('regular frozen frontend required')
    expected=json.loads(native.read_text());out.mkdir(parents=True);shutil.copy2(native,out/'native-receipt.json');media=out/'media';(media/'Source').mkdir(parents=True)
    files={'notes.txt':b'original\n','photo.png':b'\x89PNG\r\n\x1a\n','Source/file.bin':b'\0binary'}
    for name,data in files.items():(media/name).write_bytes(data)
    binary=out/'derp-media-server';shutil.copy2(backend,binary);shutil.copytree(frontend,out/'dist/client')
    with socket.socket() as reservation:reservation.bind(('127.0.0.1',0));port=reservation.getsockname()[1]
    config={'port':port,'mediaDirs':[{'path':str(media),'name':'Native contract','editableFolders':['notes.txt','Created','empty.txt','Renamed','renamed.txt','Copies']}],'dataPath':str(out/'state')}
    (out/'config.json').write_text(json.dumps(config,indent=2)+'\n')
    (out/'manifest.json').write_text(json.dumps({'backend':{'source':str(backend),'sha256':sha(binary)},'frontend':{str(p.relative_to(frontend)):sha(p) for p in sorted(frontend.rglob('*')) if p.is_file()},'native_receipt':{'path':str(native),'sha256':sha(native)},'inputs':{name:hashlib.sha256(data).hexdigest() for name,data in files.items()},'driver_sha256':sha(__file__),'config':config,'backend_source':{str(p.relative_to(backend.parents[2])):sha(p) for p in sorted((backend.parents[2]/'server').rglob('*.rs'))},'backend_lock_sha256':sha(backend.parents[2]/'Cargo.lock'),'native_sources':{name:sha(ROOT/name) for name in ('apps/derp/src/lib.rs', 'apps/derp/src/native_backend.rs', 'apps/derp/src/preferences.rs', 'apps/derp/src/file_jobs.rs', 'apps/derp/src/local.rs', 'services/filesystem/src/lib.rs', 'services/filesystem/src/resource.rs', 'personality/derp-desktop/runtime.rs', 'personality/derp-desktop/web.rs', 'personality/derp-desktop/web_json.rs', 'personality/derp-desktop/file_mutation.rs', 'personality/derp-desktop/file_transfer.rs', 'personality/derp-desktop/file_jobs.rs', 'personality/derp-desktop/preferences.rs', 'personality/derp-desktop/web_route.rs', 'personality/derp-desktop/examples/web_contract.rs', 'personality/derp-desktop/Cargo.lock')}},indent=2)+'\n')
    result={'passed':False,'native_host_contract':True,'guest_hosting':False,'full_backend_parity':False};process=None;responses=[]
    def request(method,path,data=None,headers=None):
        body=None if data is None else json.dumps(data).encode();request=urllib.request.Request(f'http://127.0.0.1:{port}'+path,data=body,method=method,headers={'Content-Type':'application/json',**(headers or {})})
        try:
            with urllib.request.urlopen(request,timeout=5) as response:status=response.status;raw=response.read()
        except urllib.error.HTTPError as error:status=error.code;raw=error.read()
        responses.append({'method':method,'path':path,'request':data,'status':status,'body_hex':raw.hex()});return status,raw
    try:
        with (out/'backend.log').open('wb') as log:
            process=subprocess.Popen([str(binary),'--production','--config-path',str(out/'config.json')],cwd=out,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
        deadline=time.monotonic()+10
        while True:
            try:
                status,_=request('GET','/api/config');assert status==200;break
            except (OSError,urllib.error.URLError):
                if process.poll() is not None or time.monotonic()>deadline:raise RuntimeError('owned copied backend failed startup')
                time.sleep(.05)
        status,raw=request('GET','/api/files?dir=');assert status==200;listed=json.loads(raw)['files']
        result['virtual_entries_not_yet_ported']=[item['path'] for item in listed if item.get('isVirtual')]
        actual=[{'path':item['path'],'name':item['name'],'mediaType':item['type'],'isDirectory':item['isDirectory'],'size':item['size']} for item in listed if not item.get('isVirtual')]
        assert sorted(actual,key=lambda item:item['path'])==sorted(expected['listed'],key=lambda item:item['path']),(actual,expected['listed'])
        status,raw=request('POST','/api/desktop/resolve',{'path':'photo.png'});assert status==200;resolved=json.loads(raw)
        assert {key:resolved[key] for key in expected['resolved']}==expected['resolved']
        status,raw=request('GET','/api/files/text?path=notes.txt');assert status==200;assert json.loads(raw)==expected['before']
        status,raw=request('POST','/api/files/edit',{'path':'notes.txt','content':'changed\n','expectedHash':expected['before']['version']});assert status==200;assert json.loads(raw)['version']==expected['savedVersion']
        status,_=request('POST','/api/files/edit',{'path':'notes.txt','content':'lost update','expectedHash':expected['before']['version']});assert status==409
        assert expected['conflict']=='Conflict' and expected['conflictPreservesRevision']
        status,raw=request('GET','/api/files/text?path=notes.txt');assert status==200;assert json.loads(raw)==expected['after'];assert (media/'notes.txt').read_bytes()==b'changed\n'
        status,_=request('GET','/api/files/text?path=Source/file.bin');assert status==400 and expected['binary']=='Binary'
        status,raw=request('GET','/api/media/photo.png',headers={'Range':'bytes=1-4'});assert status==206 and list(raw)==expected['mediaRange'],(status,raw)
        for case in expected.get('textCorpus',[]):
            status,raw=request('POST','/api/files/edit',case['input']);assert status==200;assert json.loads(raw)==case['saved']
            status,raw=request('GET','/api/files/text?path=notes.txt');assert status==200;assert json.loads(raw)==case['read']
        if 'wireSettingsBefore' in expected:
            status,raw=request('GET','/api/settings');assert status==200;assert json.loads(raw)==expected['wireSettingsBefore']
            for case in expected['settingsCases']:
                status,raw=request('POST',case['path'],case['body']);assert status==200;assert json.loads(raw)==case['response']
            status,raw=request('GET','/api/settings');assert status==200;assert json.loads(raw)==expected['wireSettingsAfter']
        for case in expected.get('fileCases',[]):
            status,raw=request(case['method'],case['path'],case['body']);assert status==200;assert json.loads(raw)==case['response'],(case,json.loads(raw))
        for case in expected.get('transferCases',[]):
            status,raw=request(case['method'],case['path'],case['body']);assert status==200;assert json.loads(raw)==case['response'],(case,json.loads(raw))
        if expected.get('transferCases'):
            assert not (media/'Created').exists()
            assert (media/'Renamed/renamed.txt').read_bytes()=='transfer 🌍'.encode()
            assert (media/'Copies/Renamed/renamed.txt').read_bytes()=='transfer 🌍'.encode()
            deleted=any(case['path']=='/api/files/delete' and case['body'].get('path')=='renamed.txt' for case in expected['transferCases'] if isinstance(case['body'],dict))
            if deleted:assert not (media/'renamed.txt').exists()
            else:assert (media/'renamed.txt').read_bytes()==b'copy changed'
        result['passed']=True;result['operations']=len(responses)
    except Exception as error:result['error']=repr(error);raise
    finally:
        if process and process.poll() is None:
            os.killpg(process.pid,signal.SIGTERM)
            try:process.wait(timeout=5)
            except subprocess.TimeoutExpired:os.killpg(process.pid,signal.SIGKILL);process.wait()
        result['owned_backend_exit']=None if process is None else process.returncode
        (out/'http-responses.json').write_text(json.dumps(responses,indent=2)+'\n');(out/'result.json').write_text(json.dumps(result,indent=2)+'\n')
if __name__=='__main__':main()
