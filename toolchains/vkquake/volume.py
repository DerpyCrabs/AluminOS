#!/usr/bin/env python3
"""Owned disposable game volume. Never format an existing path or a device."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'toolchains/ext4'))
from browser_volume import FEATURES,run,debug
from namespace_oracle import prepare as prepare_journal

def create(assets,output,vsync=1,gpu_timing=False):
    if type(gpu_timing) is not bool:raise ValueError("gpu_timing must be boolean")
    if type(vsync) is not int or vsync not in (0,1):raise ValueError("vsync must be 0 or 1")
    assets=Path(assets);output=Path(output)
    sources={}
    for name in ('pak0.pak','pak1.pak'):
        found=[p for p in assets.iterdir() if p.name.lower()==name and p.is_file()]
        if len(found)!=1:raise ValueError('missing or ambiguous '+name)
        source=found[0]
        with source.open('rb') as f:
            if f.read(4)!=b'PACK':raise ValueError('not a Quake PAK')
        sources[name]=source
    if sum(p.stat().st_size for p in sources.values())>96*1024*1024:raise ValueError('game volume capacity')
    with os.fdopen(os.open(output,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600),'wb') as image:image.truncate(128*1024*1024)
    with tempfile.TemporaryDirectory(prefix='quake-root-',dir=output.parent) as temporary:
        root=Path(temporary)/'root';(root/'native/quake/id1').mkdir(parents=True);(root/'native/quake-user').mkdir()
        hashes={}
        for name,source in sources.items():
            destination=root/'native/quake/id1'/name;shutil.copyfile(source,destination)
            hashes[name]=hashlib.sha256(destination.read_bytes()).hexdigest()
        argv=['vkquake','-basedir','/native/quake','-userdir','/native/quake-user','-current','-timedemo-frametimes','+vid_vsync',str(vsync),'+timedemo','demo1']
        if gpu_timing:argv.insert(1,'-timedemo-gputimes')
        (root/'native/quake-command').write_bytes(b'\0'.join(a.encode() for a in argv)+b'\0')
        run(['mke2fs','-t','ext4','-F','-b4096','-I256','-O',FEATURES,'-E','lazy_itable_init=0,lazy_journal_init=0,root_owner=0:0','-d',str(root),str(output)])
        commands=[]
        for p in [root,*root.rglob('*')]:
            name='/'+p.relative_to(root).as_posix() if p!=root else '/'
            writable=name in ('/','/native','/native/quake-user')
            mode='040755' if p.is_dir() else '0100444'
            commands.extend([f'set_inode_field {name} uid {1000 if writable else 0}',f'set_inode_field {name} gid {1000 if writable else 0}',f'set_inode_field {name} mode {mode}'])
        script=Path(temporary)/'permissions';script.write_text('\n'.join(commands)+'\n')
        run(['debugfs','-w','-f',str(script),str(output)])
    prepare_journal(output);run(['e2fsck','-fn',str(output)])
    for name,digest in hashes.items():
        if hashlib.sha256(debug(output,'cat /native/quake/id1/'+name)).hexdigest()!=digest:raise ValueError('game payload mismatch')
    manifest=dict(paks=hashes,argv=argv,gpu_timing=gpu_timing,bytes=output.stat().st_size)
    output.with_suffix('.json').write_text(json.dumps(manifest,indent=2)+'\n')
    return manifest

if __name__=='__main__':
    from timing import gpu_timing_enabled
    create(Path(sys.argv[1]),Path(sys.argv[2]),int(sys.argv[3]) if len(sys.argv)>3 else 1,
           gpu_timing_enabled(sys.argv[4]) if len(sys.argv)>4 else False)
