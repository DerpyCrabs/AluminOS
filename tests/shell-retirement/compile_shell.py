"""Focused ARM TU compile against authenticated SDK headers; no image/archive/guest."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import shlex
import shutil
import subprocess

HERE=Path(__file__).resolve().parent
COMPILER='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
COMMAND='af9bb8d394938d4a40b7ac97b833e409fae256caf3dafd89a469d0563458a04a'
HEADER_RECEIPT='52a4882b83ad688e5224317c77d3b2d51cf9fa0c18e549c746ffa2772342f05d'
PREIMAGE='d669625c2915fdf3611a2e13bcbffefa15cc4d0828c117c8898d3caa6e054363'
OLD_SDK='/home/crab/Projects/AluminOS-platform-d72254c1/target/audio-cxx/work'
def sha(p):return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def record(p,v):Path(p).write_text(json.dumps(v,indent=2)+'\n')
def prepare(root,evidence,sdk,command,out):
    if platform.machine()!='aarch64':raise ValueError('ARM-hosted focused compile required')
    root,evidence,sdk,command,out=[Path(p).resolve()for p in(root,evidence,sdk,command,out)]
    if out.exists()or out.is_relative_to(sdk):raise ValueError('fresh owned output outside SDK required')
    if sha(command)!=COMMAND:raise ValueError('frozen116 ShellView command differs')
    source=root/'personality/browser-shell/ShellView.cpp'
    original=evidence/'frozen116/source/personality/browser-shell/ShellView.cpp'
    if sha(original)!=PREIMAGE:raise ValueError('frozen116 ShellView preimage differs')
    source_manifest=evidence/'frozen116/source-manifest.json'
    if sha(source_manifest)!='11601dfa05e7a19713e84498fe227effb4cef7dde471bf552dcd13010dd14516':raise ValueError('frozen116 manifest differs')
    source_files=json.loads(source_manifest.read_text())['files']
    prep_path=evidence/'native099/preparation-manifest.json'
    if sha(prep_path)!='a7ea7824f0aae0574fd16cd872adf7091abff225be2f528d9cb1e65824f0d464':raise ValueError('native099 preparation differs')
    spec=importlib.util.spec_from_file_location('teardown_contract',HERE/'test_lifecycle.py');contract=importlib.util.module_from_spec(spec);spec.loader.exec_module(contract)
    reverted=source.read_text().replace(contract.ASYNC,contract.OLD).replace('#include <LibGC/Function.h>\n','',1)
    if hashlib.sha256(reverted.encode()).hexdigest()!=PREIMAGE:raise ValueError('closed descendant teardown delta required')
    out.mkdir(parents=True)
    staged=out/'source/personality/browser-shell';staged.mkdir(parents=True)
    for p in original.parent.glob('*.h'):
        if sha(p)!=source_files['personality/browser-shell/'+p.name]:raise ValueError('frozen source header differs: '+p.name)
        shutil.copyfile(p,staged/p.name)
    shutil.copyfile(source,staged/'ShellView.cpp')
    base=json.loads(command.read_text());args=[v.replace(OLD_SDK,str(sdk))for v in base]
    if sha(args[0])!=COMPILER:raise ValueError('pinned compiler required')
    if [v for v in args if v.startswith('--target=')]!=['--target=aarch64-unknown-aluminos']:raise ValueError('actual ARM ABI required')
    if not all(v in args for v in ('-march=armv8-a','-mtp=el1','-mno-outline-atomics','-DALUMINOS_NATIVE_SURFACES=1')):raise ValueError('frozen ARM flags required')
    args[args.index('-c')+1]=str(staged/'ShellView.cpp');args[args.index('-o')+1]=str(out/'ShellView.o')
    env=dict(os.environ,LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'),PYTHONDONTWRITEBYTECODE='1')
    for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH','LD_PRELOAD','LD_AUDIT'):env.pop(key,None)
    record(out/'command.json',args);shutil.copyfile(__file__,out/'executed-compile.py')
    probe=args.copy();probe[probe.index('-o')+1]='/dev/null';probe+=['-M','-MT','shell-retirement','-MF',str(out/'dependencies.d')]
    record(out/'dependency-command.json',probe)
    with(out/'dependency.log').open('wb')as log:subprocess.run(probe,cwd=out,env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    names=shlex.split((out/'dependencies.d').read_text().replace('\\\n',' ').split(':',1)[1]);deps={};uncovered=[]
    prep=json.loads(prep_path.read_text())['files']
    receipt_path=evidence/'original-header-closure.json'
    if sha(receipt_path)!=HEADER_RECEIPT:raise ValueError('recorded SDK header receipt differs')
    receipt=json.loads(receipt_path.read_text())
    if receipt['sdk']!=OLD_SDK or receipt['compiler']!=COMPILER or receipt['missing']:raise ValueError('complete recorded SDK closure required')
    sdk_dependencies=set();source_prep_matches=0
    for name in names:
        p=Path(name).resolve(strict=True)
        if not p.is_file():raise ValueError('regular dependency required')
        digest=sha(p);deps[str(p)]=digest
        if p.is_relative_to(staged):continue
        if not p.is_relative_to(sdk):uncovered.append(str(p));continue
        relative=str(p.relative_to(sdk));sdk_dependencies.add(relative)
        if receipt['files'].get(relative,{}).get('sha256')!=digest:uncovered.append(str(p));continue
        prepared=prep.get('work/'+relative)
        if prepared is not None:
            if prepared!=digest:uncovered.append(str(p))
            else:source_prep_matches+=1
    record(out/'dependencies.json',deps);record(out/'uncovered-dependencies.json',uncovered)
    if uncovered or sdk_dependencies!=set(receipt['files']):raise ValueError('recorded SDK/source preparation dependency closure differs; inspect retained paths')
    with(out/'compile.log').open('wb')as log:subprocess.run(args,cwd=out,env=env,stdout=log,stderr=subprocess.STDOUT,check=True)
    if any(sha(p)!=h for p,h in deps.items()):raise ValueError('dependency changed during compile')
    data=(out/'ShellView.o').read_bytes()
    if data[:6]!=b'\x7fELF\x02\x01'or data[16:20]!=b'\x01\x00\xb7\x00':raise ValueError('ARM64 relocatable object required')
    result=dict(source=sha(source),preimage=PREIMAGE,original_command=COMMAND,compiler=sha(args[0]),command=sha(out/'command.json'),dependency_count=len(deps),dependencies=sha(out/'dependencies.json'),recorded_sdk_header_receipt=HEADER_RECEIPT,sdk_dependencies=len(sdk_dependencies),prepared_source_header_matches=source_prep_matches,header_scope=receipt['scope'],object=sha(out/'ShellView.o'),scope='Focused type/ABI compile only; SDK prefix/source/output relocation explicit; no original-object byteidentity, image/archive/guest or Google causality claim')
    record(out/'result.json',result);print(json.dumps(result,indent=2))
if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('root',type=Path);p.add_argument('evidence',type=Path);p.add_argument('sdk',type=Path);p.add_argument('command',type=Path);p.add_argument('output',type=Path);a=p.parse_args();prepare(a.root,a.evidence,a.sdk,a.command,a.output)
