#!/usr/bin/env python3
"""Additional CPU image/media sources; never overwrite an extracted/patched tree."""
import hashlib,os,runpy,shutil,socket,subprocess,tarfile,tempfile
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862': raise SystemExit('Spark 2 only')
h=Path(__file__).resolve().parent
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
for line in (h/'web-cpu-artifacts.lock').read_text().splitlines():
 if not line or line.startswith('#'):continue
 digest,name,url=line.split();p=w/'downloads'/name
 if not p.exists():
  partial=Path(str(p)+'.partial')
  subprocess.run(['curl','-fL','--proto','=https','--proto-redir','=https','--max-time','180','--max-filesize','100000000',url,'-o',str(partial)],check=True);partial.rename(p)
 if hashlib.sha256(p.read_bytes()).hexdigest()!=digest:raise SystemExit('Checksum mismatch: '+name)
 if name.startswith('skcms-'):dest=w/'native-source/jxl/third_party/skcms';present=(dest/'skcms.h').exists()
 else:dest=w/'native-source'/name.split('-')[0];present=dest.exists()
 if not present:
  with tempfile.TemporaryDirectory(dir=w/'native-source') as tmp:
   with tarfile.open(p) as t:
    top=t.getmembers()[0].name.split('/')[0];t.extractall(tmp,filter='data')
   if name.startswith('skcms-'):shutil.copytree(tmp,dest,dirs_exist_ok=True)
   else:shutil.move(str(Path(tmp)/top),dest)
 print(name+': SHA256 verified; existing sources preserved',flush=True)
state=runpy.run_path(str(h/'browser-prepare.py'))
state['apply'](w/'native-source/png',h.parents[1]/'personality/libc/patches/libpng-1.6.50-apng.patch')

state['apply'](w/'native-source/ffmpeg',h.parents[1]/'personality/libc/patches/ffmpeg-aluminos.patch')
state['apply'](w/'native-source/skia',h.parents[1]/'personality/libc/patches/skia-cpu-pathops.patch')
