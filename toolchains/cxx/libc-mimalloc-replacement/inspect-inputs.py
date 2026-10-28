#!/usr/bin/env python3
"""Read-only accepted CDB/dependency closure; run on Spark2."""
import pathlib,hashlib,json,subprocess,sys
root=pathlib.Path(sys.argv[1]).resolve();out=pathlib.Path(sys.argv[2]);assert not out.exists()
build=root/'work/build/aarch64-libc';cdb=build/'compile_commands.json'
ninja=root/'work/host/python/ninja/data/bin/ninja'
deps=subprocess.check_output([str(ninja),'-t','deps'],cwd=build,text=True)
closure={};current=None
for line in deps.splitlines():
 if line and not line.startswith(' '):current=line.split(':',1)[0];closure[current]=[]
 elif current and line.startswith('    '):closure[current].append(line.strip())
records=[]
for e in json.loads(cdb.read_text()):
 if not e.get('output','').startswith('libc.a.p/') or not e['file'].endswith('.cpp'):continue
 src=(pathlib.Path(e['directory'])/e['file']).resolve();ds=closure.get(e['output'],[])
 records.append(dict(source=str(src),sha256=hashlib.sha256(src.read_bytes()).hexdigest(),output=e['output'],allocator_header_dependency=any(x.endswith('/mlibc/allocator.hpp') for x in ds),dependency_count=len(ds),cdb=e))
assert records and all(r['dependency_count'] for r in records)
header=root/'work/native-source/mlibc/options/internal/include/mlibc/allocator.hpp'
out.write_text(json.dumps(dict(cdb_sha256=hashlib.sha256(cdb.read_bytes()).hexdigest(),header_sha256=hashlib.sha256(header.read_bytes()).hexdigest(),reason='Conservative all C++ libc TUs rebuild: changes to inline facade must not leave old allocation-family consumers.',records=records),indent=2)+'\n')
print('all C++ libc TUs',len(records),'actual allocator header deps',sum(r['allocator_header_dependency'] for r in records))
