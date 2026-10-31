#!/usr/bin/env python3
"""Compile additive derp bindings against an authenticated read-only ARM cache."""
import argparse,hashlib,json,os,shlex,shutil,subprocess
from pathlib import Path
p=argparse.ArgumentParser()
p.add_argument('cache',type=Path);p.add_argument('output',type=Path)
p.add_argument('--shell-header',type=Path,required=True)
p.add_argument('--embedding-headers',type=Path)
a=p.parse_args();cache=a.cache.resolve();output=a.output.resolve();source=Path(__file__).resolve().parent
if not any(part in ('target','artifacts') for part in output.parts):raise SystemExit('output must be ignored target/ or artifacts/')
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
commands=cache if cache.is_file() else cache/'compile_commands.json'
entry=next(e for e in json.loads(commands.read_text()) if e['file'].endswith('/AluminOSBrowser/NativeView.cpp'))
flags=shlex.split(entry['command'])
if cache.is_file():
    compiler=Path(flags[0]);working_directory=Path(entry['directory'])
else:
    original='/home/crab/Projects/AluminOS-closure15-normal01/work'
    flags=[x.replace(original,str(cache/'work')) for x in flags]
    compiler=cache/'work/host/usr/lib/llvm-19/bin/clang++'
    flags[0]=str(compiler);working_directory=cache/'work/build/aarch64-browser'
if sha(compiler)!='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1':raise SystemExit('compiler hash differs from pinned ARM closure')
if '--target=aarch64-unknown-aluminos' not in flags:raise SystemExit('ARM flags required')
output.mkdir(parents=True,exist_ok=True)
copy=output/'source/personality/derp-desktop';copy.mkdir(parents=True,exist_ok=True)
shell=output/'source/personality/browser-shell';shell.mkdir(parents=True,exist_ok=True)
shutil.copyfile(a.shell_header,shell/'Bindings.h')
records={'compiler':sha(compiler),'compile_commands':sha(commands),'shell_header':sha(a.shell_header),'sources':{}}
if a.embedding_headers:
    for name in ('Embedding.h','ShellView.h','Profile.h'):
        header=a.embedding_headers/name
        shutil.copyfile(header,shell/name);records.setdefault('embedding_headers',{})[name]=sha(header)
for name in ('Feed.h','Bindings.h','Bindings.cpp','RustHost.cpp','AppProfile.h','AppProfile.cpp')+ (('GuestEntry.cpp','GuestEntry.h') if a.embedding_headers else ()):
    shutil.copyfile(source/name,copy/name);records['sources'][name]=sha(source/name)
(output/'provenance.json').write_text(json.dumps(records,indent=2)+'\n')
for name in ('Bindings','RustHost','AppProfile')+ (('GuestEntry',) if a.embedding_headers else ()):
    command=flags[:];command[command.index('-o')+1]=str(output/(name+'.o'));command[command.index('-c')+1]=str(copy/(name+'.cpp'))
    (output/(name+'-command.json')).write_text(json.dumps(command,indent=2)+'\n')
    subprocess.run(command,cwd=working_directory,env=dict(os.environ,LD_LIBRARY_PATH=str(compiler.parents[2]/'aarch64-linux-gnu')),check=True)
