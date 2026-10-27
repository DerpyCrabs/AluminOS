#!/usr/bin/env python3
"""Spark1 isolated, genuine ARM stack-check failure diagnostics; not production."""
import difflib,hashlib,json,os,shlex,shutil,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
here=Path(__file__).resolve().parent;r=Path.home()/'Projects/AluminOS-cxx-arm';w=r/'browser-base';out=r/'diagnostic-05';out.mkdir()
llvm=w/'host/usr/lib/llvm-19/bin';os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for k in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):os.environ.pop(k,None)
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def save(n,x):(out/n).write_text(json.dumps(x,indent=2)+'\n')
def run(n,args,cwd=None):
 args=list(map(str,args));save(n+'.command.json',dict(argv=args,cwd=str(cwd or out)))
 p=subprocess.run(args,cwd=cwd or out,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/(n+'.log')).write_text(p.stdout);(out/(n+'.status')).write_text(str(p.returncode)+'\n')
 if p.returncode:raise SystemExit(p.stdout)
original=w/'native-source/mlibc/options/internal/gcc/stack_protector.cpp';before=original.read_text()
needle='extern "C" [[noreturn]] void __stack_chk_fail() {\n';assert before.count(needle)==1
insertion='''    // Diagnostic-only derivative: no allocation, formatting library or stack scan.
    // Keep the original panic below. Return address is this function's caller.
    uintptr_t caller = reinterpret_cast<uintptr_t>(__builtin_return_address(0));
    uintptr_t guard = __stack_chk_guard;
    char message[80];
    size_t used = 0;
    auto append = [&](char const* text) {
        while (*text)
            message[used++] = *text++;
    };
    auto hex = [&](uintptr_t value) {
        constexpr char digits[] = "0123456789abcdef";
        for (unsigned shift = sizeof(uintptr_t) * 8; shift; shift -= 4)
            message[used++] = digits[(value >> (shift - 4)) & 15];
    };
    append("aluminos-stack-check caller=0x");
    hex(caller);
    append(" guard=0x");
    hex(guard);
    message[used] = 0;
    aluminos_libc_v1_LibcLog(message);
'''
after='#include <aluminos/runtime-v1.h>\n'+before.replace(needle,needle+insertion)
source=out/'source/options/internal/gcc/stack_protector.cpp';source.parent.mkdir(parents=True);source.write_text(after)
(out/'stack-check-diagnostic.patch').write_text(''.join(difflib.unified_diff(before.splitlines(True),after.splitlines(True),fromfile='a/options/internal/gcc/stack_protector.cpp',tofile='b/options/internal/gcc/stack_protector.cpp')))
row=next(c for c in json.loads((here/'upstream-libc-commands.json').read_text()) if c['file'].endswith('/stack_protector.cpp'))
args=shlex.split(row['command'].replace('/home/crab/Projects/AluminOS-cxx-entry',str(w)));flags=[];i=1
while i<len(args):
 if args[i] in ('-c','-o','-MQ','-MF'):i+=2
 elif args[i]=='-MD':i+=1
 else:flags.append(args[i]);i+=1
obj=out/Path(row['output']).name
run('compile',[args[0],'-I'+str(here/'libc-include'),*flags,'-ffunction-sections','-fdata-sections','-c',source,'-o',obj],w/'build/aarch64-libc')
run('disassembly',[llvm/'llvm-objdump','-dr','--demangle',obj]);run('header',[llvm/'llvm-readelf','-h',obj])
assert 'AArch64' in (out/'header.log').read_text()
base=r/'refresh-04/libc.a';dest=out/'libc.a';base_hash=sha(base);shutil.copyfile(base,dest)
script=(here/'build.py').read_text();ns={'hashlib':hashlib};exec(script[script.index('def members('):script.index('preserve=[]')],ns);members=ns['members']
run('archive',[llvm/'llvm-ar','rDs',dest,obj]);a,b=members(base),members(dest);assert [x[0] for x in a]==[x[0] for x in b]
changed=[x[0] for x,y in zip(a,b) if x!=y];assert changed==[obj.name]
assert sha(base)==base_hash and original.read_text()==before
save('preservation.json',dict(base=str(base),base_sha256=base_hash,sha256=sha(dest),changed_members=changed))
save('sources.json',dict(original=str(original),original_sha256=sha(original),overlay_sha256=sha(source),recipe_sha256=sha(Path(__file__))))
manifest=json.loads((r/'refresh-04/inputs-manifest.json').read_text())
for row in manifest:
 if row['name']=='libc.a':row.update(source=str(dest),base_source=str(base),base_sha256=base_hash,sha256=sha(dest))
save('inputs-manifest.json',manifest)
print(out,sha(dest))
