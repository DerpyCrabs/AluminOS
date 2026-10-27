#!/usr/bin/env python3
"""Targeted x86 LibCore replacement; never mutates native-source/old archives."""
import hashlib, json, os, re, shlex, shutil, socket, subprocess
from pathlib import Path
if socket.gethostname().split('.')[0] != 'spark-a862': raise SystemExit('Spark2 only')
w=Path.home()/'Projects/AluminOS-cxx-entry'; here=Path(__file__).resolve().parent
out=w/'build/x86_64-native-memory'
if out.exists(): raise SystemExit('Output exists; preserve this run, use another isolated work directory')
out.mkdir()
llvm=w/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for k in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'): os.environ.pop(k,None)
def digest(p): return hashlib.file_digest(p.open('rb'),'sha256').hexdigest()
def save(name,value): (out/name).write_text(json.dumps(value,indent=2)+'\n')
def run(name,args,check=True,cwd=None):
    args=list(map(str,args)); save(name+'.command.json',args)
    p=subprocess.run(args,cwd=cwd or w/'build/x86_64-browser',text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
    (out/(name+'.log')).write_text(p.stdout); (out/(name+'.status')).write_text(str(p.returncode)+'\n')
    if check and p.returncode: raise SystemExit(p.stdout)
    return p
old=w/'build/x86_64-browser/lib/liblagom-core.a'
source=w/'native-source/ladybird/Libraries/LibCore/AnonymousBuffer.cpp'
header=source.with_suffix('.h')
inputs=[old,source,header,w/'build/x86_64-native-entry-sections-04/libc.a',w/'build/x86_64-native-entry-sections-04/liblagom-ak.a',w/'build/x86_64-native-entry-sections-04/libicuuc.a',here/'anonymous-buffer.patch',here/'ownership-probe.cpp',here/'build.py']
manifest=[{'path':str(p),'sha256':digest(p)} for p in inputs]
lock=here/'inputs.lock.json'
if lock.exists() and json.loads(lock.read_text())!=manifest: raise SystemExit('Input pin mismatch')
save('inputs.lock.json',manifest)
commands=json.loads((w/'build/x86_64-browser/compile_commands.json').read_text())
base=next(c for c in commands if c['file']==str(source))
args=shlex.split(base['command']); flags=[]; i=0
while i<len(args):
    if args[i] in ('-c','-o'): i+=2
    else: flags.append(args[i]); i+=1
flags+=['-ffunction-sections','-fdata-sections','-fno-color-diagnostics']
run('probe-compile',[*flags,'-c',here/'ownership-probe.cpp','-o',out/'ownership-probe.o'])
# A focused real link catches missing impl support before changing the class.
original=json.loads((w/'build/x86_64-browser-entry-fine/strict.command.json').read_text())
archives=[Path(x) for x in original if x.endswith('.a') and not x.endswith('libaluminos-browser-entry.a')]
def probe_link(name,replace=None):
    roots=['aluminos_native_memory_ownership_probe','aluminos_native_memory_palette_probe']
    result=run(name,[llvm/'ld.lld','-static','--no-undefined','--error-limit=0','--gc-sections','-e',roots[0],*[v for r in roots for v in ('-u',r)],out/'ownership-probe.o','--start-group',*[replace if p==old and replace else p for p in archives],'--end-group','-o',out/(name+'.elf')],False)
    missing=sorted(set(re.findall(r'undefined symbol: (.+)',result.stdout)))
    (out/(name+'-undefined.txt')).write_text('\n'.join(missing)+'\n')
    assert result.returncode and missing
    return missing
before=probe_link('probe-before')
assert 'Core::AnonymousBufferImpl::create(unsigned long)' in before
patched=out/'source/Libraries/LibCore/AnonymousBuffer.cpp'; patched.parent.mkdir(parents=True)
shutil.copyfile(source,patched)
run('patch',['patch','--batch','--fuzz=0','-p1','-i',here/'anonymous-buffer.patch'],cwd=out/'source')
run('compile',[*flags,'-c',patched,'-o',out/'AnonymousBuffer.cpp.o'])
run('undefined',[llvm/'llvm-nm','--undefined-only','--demangle',out/'AnonymousBuffer.cpp.o'])
run('disassembly',[llvm/'llvm-objdump','-dr','--demangle',out/'AnonymousBuffer.cpp.o'])
run('header',[llvm/'llvm-readelf','-h',out/'AnonymousBuffer.cpp.o'])
undefined=(out/'undefined.log').read_text()
assert all(x not in undefined for x in ('anon_create','mmap','munmap','close('))
assert all(x in undefined for x in ('aligned_alloc','free','memset'))
replacement=out/old.name; shutil.copyfile(old,replacement)
run('archive',[llvm/'llvm-ar','rD',replacement,out/'AnonymousBuffer.cpp.o'])
run('index',[llvm/'llvm-ar','sD',replacement])
after=probe_link('probe-after',replacement)
assert 'Core::AnonymousBufferImpl::create(unsigned long)' not in after
# Prove untouched members byte-identical; a single object replacement only.
members=subprocess.check_output([str(llvm/'llvm-ar'),'t',str(old)],text=True).splitlines()
assert members==subprocess.check_output([str(llvm/'llvm-ar'),'t',str(replacement)],text=True).splitlines()
# Compare whole archives after normalizing the one changed member by replacement
# with its original bytes, avoiding hundreds of subprocess calls.
original_member=subprocess.check_output([str(llvm/'llvm-ar'),'p',str(old),'AnonymousBuffer.cpp.o'])
restore=out/'restore'; restore.mkdir(); (restore/'AnonymousBuffer.cpp.o').write_bytes(original_member)
check=restore/old.name; shutil.copyfile(replacement,check)
run('restore-member',[llvm/'llvm-ar','rD',check,restore/'AnonymousBuffer.cpp.o'])
# ar reindex may reorder the symbol table; compare member bytes via two archives
# extracted to isolated directories (no writes to original inputs).
for name,archive in [('old',old),('new',replacement)]:
    folder=out/('members-'+name); folder.mkdir()
    run('extract-'+name,[llvm/'llvm-ar','x',archive],cwd=folder)
changed=[m for m in members if digest(out/'members-old'/m)!=digest(out/'members-new'/m)]
assert changed==['AnonymousBuffer.cpp.o'],changed
for p in inputs: assert digest(p)==next(x['sha256'] for x in manifest if x['path']==str(p)),str(p)
save('preservation.json',{'changed_members':changed,'original_archive_sha256':digest(old),'replacement_archive_sha256':digest(replacement),'original_source_sha256':digest(source),'patched_source_sha256':digest(patched),'header_unchanged':True})
save('summary.json',{'target':'x86_64-unknown-aluminos','host':socket.gethostname(),'jobs':1,'rebuilt_objects':changed,'probe_before_undefined':len(before),'probe_after_undefined':len(after),'ownership_probe_executed':False,'palette_probe_executed':False})
print('Compiled native owned AnonymousBuffer; one LibCore member replaced; probes compiled, runtime execution pending')
