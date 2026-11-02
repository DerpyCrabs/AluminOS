#!/usr/bin/env python3
"""Freeze explicit shell assets and adapt authenticated shell and renderer compile rows.

Only path prefixes change for an allocated read-only copied cache. Engine
archives are handled independently by the unchanged candidate freezer.
"""
import argparse,hashlib,importlib.util,json,shlex,sys
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"toolchains/cxx"))
import input_cache
sys.dont_write_bytecode=True
COMMANDS_SHA='8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
COMPILER_SHA='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
ORIGINAL='/home/crab/Projects/AluminOS-closure15-normal01/work'
X86_COMMANDS_SHA='618b8a2fed59a45cb8dea27a8329104615532868b4713c422d7e36c5229c60c1'
X86_ORIGINAL='/home/crab/Projects/AluminOS-cxx-entry'
def prepare(commands,assets,output,target='aarch64'):
    if target not in ('aarch64','x86_64'):raise ValueError('unsupported desktop compiler target')
    expected,original=(COMMANDS_SHA,ORIGINAL) if target=='aarch64' else (X86_COMMANDS_SHA,X86_ORIGINAL)
    commands,assets,output=map(Path,(commands,assets,output))
    if not commands.is_absolute() or commands.is_symlink() or not commands.is_file():raise ValueError('explicit real compile database required')
    data=commands.read_bytes()
    if hashlib.sha256(data).hexdigest()!=expected:raise ValueError('compile database differs from the pinned target closure')
    if not assets.is_absolute() or assets.is_symlink() or not (assets/'index.html').is_file():raise ValueError('explicit built shell assets required')
    if not any(part in ('target','artifacts') for part in output.resolve().parts):raise ValueError('ignored output required')
    rows=[]
    for suffix in ('/AluminOSBrowser/NativeView.cpp','/LibWeb/HTML/RenderingThread.cpp','/LibWeb/HTML/Navigable.cpp','/LibJS/Parser.cpp','/LibGC/Heap.cpp','/LibGC/CellAllocator.cpp','/LibWeb/HighResolutionTime/Performance.cpp','/LibHTTP/Cache/MemoryCache.cpp','/LibWeb/Fetch/Fetching/Fetching.cpp','/LibWebView/Plugins/FontPlugin.cpp'):
        selected=[e for e in json.loads(data) if e['file'].endswith(suffix)]
        if len(selected)!=1:raise ValueError('unique native compile row required: '+suffix)
        rows.extend(selected)
    row=rows[0]
    work=commands.parent/'work'
    if not work.is_dir():work=Path(original)
    work=work.resolve();flags=[arg.replace(original,str(work)) for arg in shlex.split(row['command'])]
    compiler=work/'host/usr/lib/llvm-19/bin/clang++';flags[0]=str(compiler)
    if [flag for flag in flags if flag.startswith('--target=')]!=[f'--target={target}-unknown-aluminos'] or hashlib.sha256(compiler.read_bytes()).hexdigest()!=COMPILER_SHA:raise ValueError('pinned target compiler required')
    libraries=work/'host/usr/lib/aarch64-linux-gnu'
    if not libraries.is_dir():raise ValueError('explicit copied compiler libraries required')
    input_cache.prepare(output)
    entries=[]
    for row in rows:
        remapped=[arg.replace(original,str(work)) for arg in shlex.split(row['command'])]
        if remapped[0]!=str(compiler) or [flag for flag in remapped if flag.startswith('--target=')]!=[f'--target={target}-unknown-aluminos']:
            raise ValueError('compile row compiler/target mismatch')
        entries.append({'directory':row['directory'].replace(original,str(work)),'file':row['file'].replace(original,str(work)),'command':shlex.join(remapped)})
    input_cache.write(output/'compile_commands.json', json.dumps(entries,indent=2)+'\n')
    spec=importlib.util.spec_from_file_location('desktop_snapshot',Path(__file__).with_name('snapshot.py'));snapshot=importlib.util.module_from_spec(spec);spec.loader.exec_module(snapshot)
    input_cache.tree(assets,output/'assets')
    snapshot.record(output/'assets',output/'assets-manifest.json')
    metadata={'architecture':target,'upstream_compile_commands_sha256':expected,'compiler_sha256':COMPILER_SHA,'compiler_libraries':str(libraries),'path_remap':{'from':original,'to':str(work)},'source_commands':str(commands),'source_assets':str(assets)}
    input_cache.write(output/'inputs.json', json.dumps(metadata,indent=2)+'\n')
if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('commands');parser.add_argument('assets');parser.add_argument('output')
    parser.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64');args=parser.parse_args()
    prepare(args.commands,args.assets,args.output,args.target)
