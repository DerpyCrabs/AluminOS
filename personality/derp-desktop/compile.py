#!/usr/bin/env python3
"""Compile additive derp bindings against a pinned ARM or x86 frontend cache."""
import sys
sys.dont_write_bytecode=True
import argparse,hashlib,json,os,shlex,shutil,subprocess
from pathlib import Path
p=argparse.ArgumentParser()
p.add_argument('cache',type=Path);p.add_argument('output',type=Path)
p.add_argument('--shell-header',type=Path,required=True)
p.add_argument('--embedding-headers',type=Path)
p.add_argument('--target',choices=('aarch64','x86_64'))
a=p.parse_args();cache=a.cache.resolve();output=a.output.resolve();source=Path(__file__).resolve().parent
if not any(part in ('target','artifacts') for part in output.parts):raise SystemExit('output must be ignored target/ or artifacts/')
def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
commands=cache if cache.is_file() else cache/'compile_commands.json'
sys.path.insert(0,str(source.parent/'browser-shell'))
from compile_inputs import load,authenticate,stage_headers
entry,flags,arch=load(commands,a.target)
if cache.is_file():
    compiler=Path(flags[0]);working_directory=Path(entry['directory'])
else:
    original=str(Path(flags[0]).parents[5])
    flags=[x.replace(original,str(cache/'work')) for x in flags]
    compiler=Path(flags[0]);working_directory=Path(entry['directory'].replace(original,str(cache/'work')))
compiler,libraries=authenticate(flags)
output.mkdir(parents=True,exist_ok=True)
copy=output/'source/personality/derp-desktop';copy.mkdir(parents=True,exist_ok=True)
shell=output/'source/personality/browser-shell';shell.mkdir(parents=True,exist_ok=True)
shutil.copyfile(a.shell_header,shell/'Bindings.h')
shutil.copyfile(a.shell_header.parent/'Trace.h',shell/'Trace.h')
include,headers=stage_headers(source.parents[1],output,arch)
records={'headers':headers,'target':arch,'compiler':sha(compiler),'compile_commands':sha(commands),'shell_header':sha(a.shell_header),'trace_header':sha(a.shell_header.parent/'Trace.h'),'sources':{},'helper':sha(__file__),'input_selection':sha(source.parent/'browser-shell/compile_inputs.py')}
if a.embedding_headers:
    for name in ('Embedding.h','ShellView.h','Profile.h'):
        header=a.embedding_headers/name
        shutil.copyfile(header,shell/name);records.setdefault('embedding_headers',{})[name]=sha(header)
for name in ('Feed.h','Bindings.h','Bindings.cpp','RustHost.cpp','AppProfile.h','AppProfile.cpp')+ (('GuestEntry.cpp','GuestEntry.h') if a.embedding_headers else ()):
    shutil.copyfile(source/name,copy/name);records['sources'][name]=sha(source/name)
(output/'provenance.json').write_text(json.dumps(records,indent=2)+'\n')
for name in ('Bindings','RustHost','AppProfile')+ (('GuestEntry',) if a.embedding_headers else ()):
    command=flags[:]
    if include:command.insert(1,'-I'+str(include))
    command[command.index('-o')+1]=str(output/(name+'.o'));command[command.index('-c')+1]=str(copy/(name+'.cpp'))
    command=['ccache', *command]
    (output/(name+'-command.json')).write_text(json.dumps(command,indent=2)+'\n')
    environment=dict(os.environ,LD_LIBRARY_PATH=str(libraries),PYTHONDONTWRITEBYTECODE='1',CCACHE_COMPILERCHECK='content')
    for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):environment.pop(key,None)
    subprocess.run(command,cwd=working_directory,env=environment,check=True)
