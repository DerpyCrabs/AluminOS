#!/usr/bin/env python3
"""Focused Spark2 model plus native ABI compilation; no browser rebuild."""
import hashlib,json,os,pathlib,socket,subprocess,sys
assert socket.gethostname().split('.')[0]=='spark-a862'
root=pathlib.Path(sys.argv[1]).resolve()
out=pathlib.Path(sys.argv[2]).resolve();out.mkdir()
baseline=pathlib.Path('/home/crab/Projects/AluminOS-closure15-normal01/work')
cc=baseline/'host/usr/bin/clang++-19'
records=json.loads(pathlib.Path('/home/crab/Projects/AluminOS-jemalloc-runtime02/commands.json').read_text())
# Use the exact successful native pages.c ABI command, replacing only paths.
record=next(r for r in records if any(str(x).endswith('/native-pages.c') for x in r['argv']))
cc=pathlib.Path(record['argv'][0]);assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
os.environ['LD_LIBRARY_PATH']=str(baseline/'host/usr/lib/aarch64-linux-gnu')
source=root/'toolchains/cxx/libc-jemalloc/native-pages.c'
args=record['argv'][:]
for i,x in enumerate(args):
    if x.endswith('/native-pages.c'):args[i]=str(source)
    if i and args[i-1] in ('-o','-MF'):args[i]=str(out/('pages.o' if args[i-1]=='-o' else 'pages.d'))
subprocess.run(args,cwd=record['cwd'],check=True)
# Empty dependency headers let the host model supply the service ABI; the
# production adapter itself is included byte-for-byte, not translated/copied.
for name in ['jemalloc/internal/jemalloc_preamble.h','jemalloc/internal/jemalloc_internal_includes.h','jemalloc/internal/pages.h','aluminos/runtime-v1.h']:
    p=out/name;p.parent.mkdir(parents=True,exist_ok=True);p.write_text('')
model=root/'tests/runtime-performance/allocator/backing-pool/model.c'
cmd=[str(cc),'-x','c','-std=c11','-O2','-g','-Wall','-Wextra','-Werror','-pthread','-I'+str(out),'-I'+str(source.parent),str(model),'-o',str(out/'model')]
subprocess.run(cmd,check=True)
result=subprocess.check_output([str(out/'model')],text=True,timeout=60)
summary={'source_sha256':hashlib.sha256(source.read_bytes()).hexdigest(),'compiler_sha256':hashlib.sha256(cc.read_bytes()).hexdigest(),'native_compile':'PASS','host_model':result.strip(),'native_execution':False}
(out/'result.json').write_text(json.dumps(summary,indent=2)+'\n');print(json.dumps(summary))
