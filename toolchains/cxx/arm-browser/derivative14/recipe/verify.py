#!/usr/bin/env python3
import hashlib,json,sys
from pathlib import Path
base=Path(sys.argv[1]);new=Path(sys.argv[2]);out=Path(sys.argv[3])
def digest(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def members(p):
 with p.open('rb') as f:
  assert f.read(8)==b'!<arch>\n';result=[];strings=b''
  while h:=f.read(60):
   assert len(h)==60 and h[58:]==b'`\n';n=int(h[48:58]);data=f.read(n)
   if n%2:f.read(1)
   name=h[:16].strip()
   if name==b'//':strings=data
   elif name!=b'/':
    if name.startswith(b'/'):name=strings[int(name[1:]):].split(b'/\n',1)[0]
    result.append((name.decode().rstrip('/'),hashlib.sha256(data).hexdigest()))
 return result
pins=json.loads(Path(sys.argv[4]).read_text());assert len(pins)==76
for r in pins:assert digest(base/r['name'])==r['sha256'],r['name']
assert digest(base/'allocator-bridge.o')=='b328fd42568d144b6c81c9989475d7169db033e07a695ee7c614a273692ef306'
expected={'liblagom-web.a':['BackingStoreManager.cpp.o','RenderingThread.cpp.o'],'liblagom-webview.a':['NativeView.cpp.o']}
records=[]
for p in sorted(base.glob('*.a')):
 q=new/p.name
 if p.name in expected:
  a,b=members(p),members(q);assert [r[0] for r in a]==[r[0] for r in b]
  changed=[x[0] for x,y in zip(a,b) if x!=y];assert sorted(changed)==expected[p.name],changed
 else:assert digest(p)==digest(q);changed=[]
 records.append(dict(name=p.name,base_sha256=digest(p),sha256=digest(q),changed_members=changed))
assert len(records)==76
assert digest(base/'allocator-bridge.o')==digest(new/'allocator-bridge.o')
out.write_text(json.dumps(records,indent=2)+'\n')
