#!/usr/bin/env python3
"""Exercise actual file-workflow data authentication; never build/start a guest."""
import argparse,copy,hashlib,importlib.util,json,os,shutil
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    parser=argparse.ArgumentParser();parser.add_argument('receipt',type=Path);parser.add_argument('sha256');parser.add_argument('output',type=Path);args=parser.parse_args();out=args.output.absolute()
    if out.exists()or out.resolve()!=out or not any(out.is_relative_to(ROOT/name)for name in ('target','artifacts')):raise ValueError('fresh owned ignored controls output required')
    if sha(args.receipt)!=args.sha256:raise ValueError('actual input receipt pin differs')
    original=json.loads(args.receipt.read_text());out.mkdir();document=copy.deepcopy(original)
    for name in ('frontend','library'):
        source=Path(original[name]['root']);target=out/name;shutil.copytree(source,target);manifest=out/(name+'-manifest.json');shutil.copyfile(original[name]['manifest'],manifest)
        document[name].update(root=str(target),manifest=str(manifest))
    spec=importlib.util.spec_from_file_location('actual_native_file_inputs',ROOT/'apps/derp/native_host_inputs.py');inputs=importlib.util.module_from_spec(spec);spec.loader.exec_module(inputs);selected=inputs.candidate(original['candidate']);rows=[]
    def run(name,value,mutate=None,expected=True):
        path=out/(name+'.json');path.write_text(json.dumps(value,indent=2)+'\n');pin=sha(path)
        if mutate:mutate()
        try:result=inputs.workflow_inputs('files',selected,path,pin)
        except ValueError as error:
            if expected:raise
            rows.append({'case':name,'accepted':False,'error':str(error),'receipt_sha256':pin});return
        if not expected:raise AssertionError('corrupt native data accepted: '+name)
        assert result['library_files']==6;rows.append({'case':name,'accepted':True,'result':result,'receipt_sha256':pin})
    run('valid-relocated-actual-data',document)
    wrong=copy.deepcopy(document);wrong['candidate']='contextinitialized-runtime01@'+inputs.CANDIDATES['contextinitialized-runtime01'];run('wrong-candidate',wrong,expected=False)
    for label,key in [('wrong-frontend-count','frontend'),('wrong-library-count','library')]:
        wrong=copy.deepcopy(document);wrong[key]['files']-=1;run(label,wrong,expected=False)
    wrong=copy.deepcopy(document);wrong['fixture_hashes']['Source/payload.txt']='0'*64;run('wrong-payload-receipt',wrong,expected=False)
    # Each destructive negative owns its whole separate Library copy. Never
    # chmod, link, remove or mutate the immutable supplied source or shared good.
    for kind in ('missing','extra','changed','symlink'):
        target=out/('library-'+kind);shutil.copytree(Path(document['library']['root']),target)
        for path in [target,*target.rglob('*')]:path.chmod(0o755 if path.is_dir()else 0o644)
        wrong=copy.deepcopy(document);wrong['library']['root']=str(target)
        if kind=='missing':(target/'Source/payload.txt').unlink()
        elif kind=='extra':(target/'unexpected.txt').write_bytes(b'extra')
        elif kind=='changed':(target/'Source/payload.txt').write_bytes(b'wrong')
        else:(target/'Source/payload.txt').unlink();(target/'Source/payload.txt').symlink_to(Path(document['library']['root'])/'Source/payload.txt')
        run('library-'+kind,wrong,expected=False)
    result={'scope':'actual closed file-workflow input authentication only; no image/guest','source_receipt_sha256':args.sha256,'helpers':{str(path.relative_to(ROOT)):sha(path)for path in (ROOT/'apps/derp/native_host_inputs.py',ROOT/'apps/derp/bundle.py',Path(__file__))},'cases':rows};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()
