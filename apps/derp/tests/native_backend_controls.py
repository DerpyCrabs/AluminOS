#!/usr/bin/env python3
"""Executable negative controls against fresh actual copied backend instances."""
import argparse,json,os,subprocess,sys
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
p=argparse.ArgumentParser();p.add_argument('output',type=Path);p.add_argument('--backend',type=Path,required=True);p.add_argument('--frontend',type=Path,required=True);p.add_argument('--native',type=Path,required=True);a=p.parse_args()
out=a.output.resolve()
if os.uname().machine!='aarch64' or not out.is_relative_to(ROOT/'artifacts') or out.exists():raise ValueError('fresh ARM remote artifacts output required')
out.mkdir(parents=True);receipt=json.loads(a.native.read_text());results={}
for name in ('wrong_hash','wrong_kind','wrong_media_range'):
    changed=json.loads(json.dumps(receipt))
    if name=='wrong_hash':changed['savedVersion']='0'*64
    elif name=='wrong_kind':changed['resolved']['mediaType']='video'
    else:changed['mediaRange']=[0]*4
    source=out/(name+'.json');source.write_text(json.dumps(changed,indent=2)+'\n')
    with (out/(name+'.log')).open('wb') as log:
        result=subprocess.run([sys.executable,'-B',str(Path(__file__).with_name('native_backend_contract.py')),str(out/name),'--backend',str(a.backend),'--frontend',str(a.frontend),'--native',str(source)],cwd=ROOT,stdout=log,stderr=subprocess.STDOUT)
    observation=json.loads((out/name/'result.json').read_text());assert result.returncode!=0 and observation['passed'] is False and observation['owned_backend_exit']==0,(name,observation)
    assert (out/name/'http-responses.json').is_file(),'actual server operation evidence required'
    results[name]={'rejected':True,'owned_backend_exit':observation['owned_backend_exit']}
(out/'result.json').write_text(json.dumps(results,indent=2)+'\n');print('three actual-server contract mutations rejected; owned backends exited')
