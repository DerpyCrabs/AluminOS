#!/usr/bin/env python3
"""Read-only post-build provenance; no compilation or input mutation."""
import hashlib,json,os,shlex,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
root=Path('/home/crab/Projects/AluminOS-cxx-arm');out=root/'refresh-10'
def sha(path):
 with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
text=(out/'entry.d').read_text().replace('\\\n',' ')
cwd=root/'browser-base/build/aarch64-browser'
headers={}
for name in shlex.split(text.split(':',1)[1]):
 p=Path(name);p=(cwd/p).resolve() if not p.is_absolute() else p.resolve()
 headers[str(p)]=sha(p)
(out/'compiler-inputs.json').write_text(json.dumps(headers,indent=2)+'\n')
llvm=root/'browser-base/host/usr/lib/llvm-19/bin'
(out/'tool-executables.json').write_text(json.dumps({name:sha(llvm/name) for name in ['clang++','llvm-ar','llvm-readelf','llvm-nm']},indent=2)+'\n')
inputs=root/'inputs-10'
assert inputs.stat().st_mode&0o777==0o555
assert all(p.stat().st_mode&0o777==0o444 for p in inputs.iterdir() if p.is_file())
print(json.dumps(dict(input_files=len(headers),archive_count=len(list(inputs.glob('*.a'))),directory_mode='0555',files_mode='0444'),indent=2))
