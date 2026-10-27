#!/usr/bin/env python3
"""Export compact evidence, preserving hashes of full remote logs."""
from pathlib import Path
import hashlib,json,os,shutil,socket,subprocess
if socket.gethostname().split('.')[0]!='spark-a862':raise SystemExit('Spark 2 only')
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
src=w/'logs/web-cpu';dst=w/'web-cpu-evidence';dst.mkdir(exist_ok=True)
index=[]
for p in sorted(src.rglob('*')):
 if not p.is_file() or p.suffix=='.elf':continue
 rel=p.relative_to(src);data=p.read_bytes();index.append(dict(path=str(rel),bytes=len(data),sha256=hashlib.sha256(data).hexdigest()))
 out=dst/rel;out.parent.mkdir(parents=True,exist_ok=True)
 if p.suffix in ('.json','.txt','.status') or '-audit' in str(rel.parent) or '-link-before' in str(rel.parent) or any(x in p.name for x in ('-before.log','webgl-check','full-probe','patch-reconstruction','prepare','syntax-check')):
  out.write_bytes(data)
 else:
  out.with_suffix(out.suffix+'.tail.txt').write_text('EXCERPT: last 20 lines. Full log hash/size in log-index.json; full file retained on Spark 2 under logs/web-cpu.\n'+'\n'.join(data.decode(errors='replace').splitlines()[-20:])+'\n')
(dst/'log-index.json').write_text(json.dumps(index,indent=2)+'\n')
l=w/'host/usr/lib/llvm-19/bin';os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for a in ('aarch64','x86_64'):
 b=w/f'build/{a}-browser';out=dst/a;out.mkdir(exist_ok=True)
 objs=list((b/'Libraries/LibWeb/CMakeFiles/AluminOSWebCanvas.dir').rglob('*.o'))
 records=[]
 for p in sorted(objs):
  header=subprocess.check_output([str(l/'llvm-readobj'),'--file-headers',str(p)],text=True)
  expected='EM_AARCH64' if a=='aarch64' else 'EM_X86_64'
  assert expected in header and 'Relocatable' in header
  records.append(dict(path=str(p.relative_to(b)),sha256=hashlib.sha256(p.read_bytes()).hexdigest(),bytes=p.stat().st_size,machine=expected))
 (out/'canvas-objects.json').write_text(json.dumps(records,indent=2)+'\n')
 for name in ['config.h','config_components.h','libc-functions.txt','ffbuild/config.mak']:
  p=w/f'build/{a}-ffmpeg'/name;dest=out/'ffmpeg'/name;dest.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(p,dest)
 generated=[]
 for name in ('HTMLCanvasElementPrototype.cpp','OffscreenCanvasPrototype.cpp','WindowExposedInterfaces.cpp','IntrinsicDefinitions.cpp'):
  p=b/'Libraries/LibWeb/Bindings'/name;generated.append(dict(path=str(p.relative_to(b)),sha256=hashlib.sha256(p.read_bytes()).hexdigest()))
 (out/'generated-cpu-bindings.json').write_text(json.dumps(generated,indent=2)+'\n')
p=w/'downloads/libpng-1.6.50-apng.patch.gz'
(dst/'apng-provenance.json').write_text(json.dumps(dict(url='https://downloads.sourceforge.net/project/libpng-apng/libpng16/1.6.50/libpng-1.6.50-apng.patch.gz',vcpkg_port_tree='54b6eefbef1cb0f477c6eb54e2236badd140feea',sha512=hashlib.sha512(p.read_bytes()).hexdigest(),patch_sha256=hashlib.sha256((Path(__file__).resolve().parents[2]/'personality/libc/patches/libpng-1.6.50-apng.patch').read_bytes()).hexdigest()),indent=2)+'\n')
print(dst, 'exported bytes',sum(p.stat().st_size for p in dst.rglob('*') if p.is_file()))
