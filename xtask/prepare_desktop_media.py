#!/usr/bin/env python3
"""Freeze explicit shell assets and adapt one authenticated ARM compile row.

Only path prefixes change for an allocated read-only copied cache. Engine
archives are handled independently by the unchanged candidate freezer.
"""
import hashlib,importlib.util,json,shlex,sys
from pathlib import Path
sys.dont_write_bytecode=True
COMMANDS_SHA='8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
COMPILER_SHA='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
ORIGINAL='/home/crab/Projects/AluminOS-closure15-normal01/work'
def prepare(commands,assets,output):
    commands,assets,output=map(Path,(commands,assets,output))
    if not commands.is_absolute() or commands.is_symlink() or not commands.is_file():raise ValueError('explicit real compile database required')
    data=commands.read_bytes()
    if hashlib.sha256(data).hexdigest()!=COMMANDS_SHA:raise ValueError('compile database differs from accepted ARM closure')
    if not assets.is_absolute() or assets.is_symlink() or not (assets/'index.html').is_file():raise ValueError('explicit built shell assets required')
    if not any(part in ('target','artifacts') for part in output.resolve().parts):raise ValueError('ignored output required')
    row=next(e for e in json.loads(data) if e['file'].endswith('/AluminOSBrowser/NativeView.cpp'))
    work=commands.parent/'work'
    if not work.is_dir():work=Path(ORIGINAL)
    work=work.resolve();flags=[arg.replace(ORIGINAL,str(work)) for arg in shlex.split(row['command'])]
    compiler=work/'host/usr/lib/llvm-19/bin/clang++';flags[0]=str(compiler)
    if '--target=aarch64-unknown-aluminos' not in flags or hashlib.sha256(compiler.read_bytes()).hexdigest()!=COMPILER_SHA:raise ValueError('pinned ARM compiler required')
    libraries=work/'host/usr/lib/aarch64-linux-gnu'
    if not libraries.is_dir():raise ValueError('explicit copied compiler libraries required')
    output.mkdir()
    entry={'directory':row['directory'].replace(ORIGINAL,str(work)),'file':row['file'].replace(ORIGINAL,str(work)),'command':shlex.join(flags)}
    (output/'compile_commands.json').write_text(json.dumps([entry],indent=2)+'\n')
    spec=importlib.util.spec_from_file_location('desktop_snapshot',Path(__file__).with_name('snapshot.py'));snapshot=importlib.util.module_from_spec(spec);spec.loader.exec_module(snapshot)
    snapshot.snapshot(assets,output/'assets',output/'assets-manifest.json')
    metadata={'upstream_compile_commands_sha256':COMMANDS_SHA,'compiler_sha256':COMPILER_SHA,'compiler_libraries':str(libraries),'path_remap':{'from':ORIGINAL,'to':str(work)},'source_commands':str(commands),'source_assets':str(assets)}
    (output/'inputs.json').write_text(json.dumps(metadata,indent=2)+'\n')
if __name__=='__main__':prepare(*sys.argv[1:])
