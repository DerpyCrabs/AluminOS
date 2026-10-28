#!/usr/bin/env python3
"""Compare two completed Spark2 builds, including absence of eager constructors."""
import hashlib,json,os,pathlib,socket,subprocess,sys
assert socket.gethostname().split('.')[0]=='spark-a862'
a,b=map(pathlib.Path,sys.argv[1:]);w=pathlib.Path('/home/crab/Projects/AluminOS-closure15-normal01/work')
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
result={}
for name in ['libaluminos-jemalloc-private.a','jemalloc-private.rel.o']:
 assert (a/name).read_bytes()==(b/name).read_bytes(),name
 result[name]={'sha256':hashlib.sha256((b/name).read_bytes()).hexdigest(),'bytes':(b/name).stat().st_size}
sections=subprocess.check_output([str(w/'host/usr/lib/llvm-19/bin/llvm-readelf'),'-S',str(b/'jemalloc-private.rel.o')],text=True)
assert '.init_array' not in sections and '.ctors' not in sections
(b/'sections.txt').write_text(sections)
result.update(first=str(a.resolve()),second=str(b.resolve()),byte_identical=True,eager_constructors=False)
(b/'reproducibility.json').write_text(json.dumps(result,indent=2)+'\n')
print(json.dumps(result,indent=2))
