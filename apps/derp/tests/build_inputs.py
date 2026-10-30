#!/usr/bin/env python3
"""ARM Cargo regression: external UI compiler/assets changes invalidate cache."""
import json,os,subprocess,sys
from pathlib import Path
root=Path(__file__).resolve().parents[3]
if os.uname().machine!='aarch64':raise SystemExit('ARM runner required')
out=Path(sys.argv[1]).resolve()
if not any(out.is_relative_to(root/name) for name in ('target','artifacts')):raise ValueError('ignored output required')
out.mkdir(parents=True,exist_ok=False)
for name in ('ALUMINOS_BROWSER_INPUTS','ALUMINOS_SHELL_COMPILE_COMMANDS','ALUMINOS_SHELL_ASSETS'):
    if not os.environ.get(name):raise ValueError(f'explicit {name} required')
command=['cargo','+nightly-2026-10-26','check','--locked','-p','aluminos-kernel','--target','aarch64-unknown-none','-Zbuild-std=core,alloc','-Zbuild-std-features=','--features','test-browser-shell','--target-dir',str(root/'target/derp-build-input-regression'),'-j4']
(out/'command.json').write_text(json.dumps(command,indent=2))
def run(name,overrides,success):
    with (out/(name+'.log')).open('w') as log:
        result=subprocess.run(command,cwd=root,env=dict(os.environ,CARGO_BUILD_JOBS='4',**overrides),stdout=log,stderr=subprocess.STDOUT)
    assert (result.returncode==0)==success,f'{name}: unexpected Cargo status {result.returncode}; external input may have reused stale output'
run('initial',{},True)
for name in ('ALUMINOS_SHELL_COMPILE_COMMANDS','ALUMINOS_SHELL_ASSETS'):
    run(name.lower(),{name:str(out/('missing-'+name))},False)
    run(name.lower()+'-restored',{},True)
print('ARM external UI inputs invalidate cached Cargo build and recover')
