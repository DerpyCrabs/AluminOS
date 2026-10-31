#!/usr/bin/env python3
"""Executable input-freezing checks using the explicit accepted ARM cache."""
import json,os,subprocess,sys,time
from pathlib import Path
root=Path(__file__).resolve().parent.parent
out=root/'target/desktop-media-input-tests'/str(time.time_ns());out.mkdir(parents=True)
commands=Path(os.environ['ALUMINOS_SHELL_COMPILE_COMMANDS']);assets=Path(os.environ['ALUMINOS_SHELL_ASSETS'])
helper=root/'xtask/prepare_desktop_media.py'
def run(name,db,source,expected):
    with (out/(name+'.log')).open('wb') as log:
        result=subprocess.run([sys.executable,str(helper),str(db),str(source),str(out/name)],stdout=log,stderr=log,timeout=20)
    assert (result.returncode==0)==expected,name
run('valid',commands,assets,True)
metadata=json.loads((out/'valid/inputs.json').read_text());assert metadata['upstream_compile_commands_sha256']=='8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
manifest=json.loads((out/'valid/assets-manifest.json').read_text())['files'];assert 'index.html' in manifest
row=json.loads((out/'valid/compile_commands.json').read_text())[0];assert '--target=aarch64-unknown-aluminos' in row['command']
bad=out/'bad.json';bad.write_text('[]');run('wrong-db',bad,assets,False)
link=out/'linked-assets';link.symlink_to(assets,target_is_directory=True);run('symlink',commands,link,False)
run('missing-assets',commands,out/'missing',False)
print('PASS: accepted ARM compile paths/assets frozen; changed database, missing assets and symlinks rejected')
