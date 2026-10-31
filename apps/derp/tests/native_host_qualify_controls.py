#!/usr/bin/env python3
"""Corrupt owned metadata copies of a passed receipt; never starts a guest.

Unchanged large evidence uses hardlinks. Every mutated file is unlinked first,
so no failed/source capture, log or result inode can be modified by a control.
"""
import argparse,hashlib,json,os,re,shutil,subprocess,sys
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def main():
    p=argparse.ArgumentParser();p.add_argument('capsule',type=Path);p.add_argument('output',type=Path);p.add_argument('--prepared-sha256',required=True);a=p.parse_args();source=a.capsule.resolve();out=a.output.resolve()
    if not source.is_relative_to(ROOT/'artifacts')or not out.is_relative_to(ROOT/'artifacts')or out.exists():raise ValueError('owned completed capsule and fresh ignored output required')
    originals={name:hashlib.sha256((source/name).read_bytes()).hexdigest()for name in ('result.json','manual-review.json','serial.log')};stages=json.loads((source/'stages.json').read_text());cold=stages['native-reopened']['capture'];originals[cold]=hashlib.sha256((source/cold).read_bytes()).hexdigest();out.mkdir();cases=[]
    for name in ('unwritten-result','unreviewed-content','wrong-save-generation','missing-retirement','failed-physical-key','changed-cold-capture','invalid-gc-root','invalid-vm-root'):
        capsule=out/name;shutil.copytree(source,capsule,copy_function=os.link)
        def replace(relative,data):
            target=capsule/relative;target.unlink();target.write_bytes(data)
        if name=='unwritten-result':document=json.loads((capsule/'result.json').read_text());document['native_save_receipt']=False;replace('result.json',json.dumps(document).encode())
        elif name=='unreviewed-content':document=json.loads((capsule/'manual-review.json').read_text());document['exact_replacement_content_verified']=False;replace('manual-review.json',json.dumps(document).encode())
        elif name=='changed-cold-capture':data=bytearray((capsule/cold).read_bytes());data[-1]^=1;replace(cold,data)
        else:
            text=(capsule/'serial.log').read_text()
            if name=='wrong-save-generation':text,count=re.subn(r'(derp-local dispatch cpp=68 generation=)2( key=66 headers=200)',r'\g<1>3\2',text);assert count==1
            elif name=='missing-retirement':text,count=re.subn(r'Shell retirement barrier view=4(?=\r?\n|$)','removed retirement evidence',text);assert count==1
            elif name=='failed-physical-key':text,count=re.subn(r'(Shell input completed view=4 token=\d+ status=)0',r'\g<1>8',text,count=1);assert count==1
            else:text+='\nAluminOS-'+('gc'if name=='invalid-gc-root'else'vm')+'-invalid-root cell=1\n'
            replace('serial.log',text.encode())
        command=[sys.executable,'-B',str(ROOT/'apps/derp/tests/native_host_qualify.py'),str(capsule),str(out/(name+'-unexpected-pass.json')),'--prepared-sha256',a.prepared_sha256]
        with (out/(name+'.log')).open('wb')as log:result=subprocess.run(command,stdout=log,stderr=subprocess.STDOUT)
        assert result.returncode!=0 and not(out/(name+'-unexpected-pass.json')).exists(),name;cases.append({'name':name,'exit':result.returncode,'rejected':True})
    for name,digest in originals.items():assert hashlib.sha256((source/name).read_bytes()).hexdigest()==digest,'original evidence changed'
    (out/'result.json').write_text(json.dumps({'passed':True,'negative_cases':cases,'originals_unchanged':True,'guest_started':False,'source_hashes':originals},indent=2)+'\n');print((out/'result.json').read_text())
if __name__=='__main__':main()
