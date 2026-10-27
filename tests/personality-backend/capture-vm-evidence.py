#!/usr/bin/env python3
"""Read-only evidence capture on Spark2; no build or guest execution."""
from pathlib import Path
import hashlib,json,re,runpy,socket
assert socket.gethostname()=='spark-a862'
root=Path(__file__).resolve().parents[2]
out=root/'tests/personality-backend/evidence/vm-0070'
mask=runpy.run_path(str(root/'scripts/arch-check.py'))['code_only']
paths=[root/'kernel/src/personality_backend.rs',*sorted((root/'personality/libc/runtime/src').glob('*.rs'))]
(out/'unsafe-counts.json').write_text(json.dumps({str(p.relative_to(root)):len(re.findall(r'\bunsafe\b',mask(p.read_text()))) for p in paths},indent=2)+'\n')
base=Path('/home/crab/Projects/AluminOS-cxx-entry')
files={
 'native-source/mlibc/options/internal/generic/allocator.cpp':[(14,24),(47,60),(134,148)],
 'build/x86_64-libc/internal-config.h':[(1,16)],
 'native-source/ladybird/Libraries/LibGC/BlockAllocator.cpp':[(85,95)],
 'native-source/ladybird/Libraries/LibGC/WeakBlock.cpp':[(19,29)],
 'native-source/ladybird/Libraries/LibCore/MappedFile.cpp':[(30,68)],
 'native-source/ladybird/Libraries/LibCore/System.cpp':[(860,878)],
 'native-source/fontconfig/src/fccache.c':[(954,1009)],
}
records=[];text=[]
for name,ranges in files.items():
 p=base/name;data=p.read_bytes();records.append(dict(path=str(p),sha256=hashlib.sha256(data).hexdigest()))
 text.append('\n## '+str(p)+'\n')
 lines=data.decode().splitlines()
 for first,last in ranges:text.extend(f'{n}: {lines[n-1]}' for n in range(first,min(last,len(lines))+1))
(out/'caller-inputs.json').write_text(json.dumps(records,indent=2)+'\n')
(out/'callers.txt').write_text('\n'.join(text)+'\n')
imports=root/'personality/libc/browser-entry/evidence/native-memory/undefined.txt'
if imports.exists():
 exports=set((root/'tests/personality-backend/expected-exports.txt').read_text().splitlines())
 remaining=sorted(x for x in imports.read_text().splitlines() if x.startswith('aluminos_libc') and x not in exports)
 (out/'browser-pending.txt').write_text('\n'.join(remaining)+'\n')
print((out/'unsafe-counts.json').read_text())
