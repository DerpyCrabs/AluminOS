#!/usr/bin/env python3
"""Execute the real Cxx smoke and require its softfloat negative to fail early."""
import argparse
import json
import os
from pathlib import Path
import socket
import subprocess

ROOT=Path(__file__).resolve().parents[2]

def main(out):
    if socket.gethostname().split('.')[0] not in ('spark-a862','spark-acb5'):
        raise RuntimeError('native x86 ABI regressions execute on Sparks only')
    out.mkdir(parents=True,exist_ok=False)
    results={}
    for name,negative in [('positive',False),('softfloat-negative',True)]:
        env=dict(os.environ)
        env.pop('ALUMINOS_X86_SOFTFLOAT_NEGATIVE',None)
        if negative:env['ALUMINOS_X86_SOFTFLOAT_NEGATIVE']='1'
        before=set((ROOT/'target/xtask/logs').glob('run-*'))
        with (out/f'{name}.log').open('wb') as log:
            result=subprocess.run(['cargo','xtask','run','--target','x86_64','--case','cxx','--timeout','90'],
                                  cwd=ROOT,env=env,stdout=log,stderr=subprocess.STDOUT)
        created=set((ROOT/'target/xtask/logs').glob('run-*'))-before
        if len(created)!=1:raise RuntimeError(f'{name}: expected one isolated invocation, got {created}')
        invocation=created.pop()
        cases=list(invocation.glob('x86_64-cxx-*'))
        if len(cases)!=1:raise RuntimeError(f'{name}: no unique executed guest')
        case=cases[0]
        verdict=(case/'result.txt').read_text()
        serial=(case/'serial.log').read_text()
        passed=(result.returncode==0 and 'result=Ok(Pass)' in verdict) if not negative else (
            result.returncode!=0 and 'timeout=false' in verdict and
            'cxx-required error=NativeMathAbi(1)' in serial and 'AluminOS: CXX failure' in serial)
        results[name]=dict(pass_=passed,invocation=str(invocation),case=str(case),returncode=result.returncode)
        results[name]['pass']=results[name].pop('pass_')
        (out/'results.json').write_text(json.dumps(results,indent=2)+'\n')
        if not passed:raise RuntimeError(f'{name}: native math ABI regression failed; see {out}')

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output',type=Path,required=True)
    args=parser.parse_args()
    main(args.output.resolve())
