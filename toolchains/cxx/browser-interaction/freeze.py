#!/usr/bin/env python3
"""Finalize derivative evidence/pins without compiling or running target code."""
import hashlib,json,socket
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862':raise SystemExit('Spark2 only')
w=Path.home()/'Projects/AluminOS-cxx-entry';here=Path(__file__).resolve().parent
out=w/'build/x86_64-browser-interaction'; recipe=w/'recipe/personality/libc'
def digest(p):return hashlib.file_digest(p.open('rb'),'sha256').hexdigest()
def save(name,value):(out/name).write_text(json.dumps(value,indent=2)+'\n')
def members(path):
 result=[];names=b''
 with path.open('rb') as f:
  assert f.read(8)==b'!<arch>\n'
  while header:=f.read(60):
   assert len(header)==60 and header[58:]==b'`\n'
   name=header[:16].decode().strip();length=int(header[48:58]);remaining=length
   h=hashlib.sha256()
   if name=='//':names=f.read(length);remaining=0
   while remaining:
    data=f.read(min(remaining,1024*1024));assert data;remaining-=len(data);h.update(data)
   if length%2:f.read(1)
   if name in ('/','//','/SYM64/'):continue
   if name.startswith('/'):
    offset=int(name[1:]);name=names[offset:names.index(b'/\n',offset)].decode()
   else:name=name.removesuffix('/')
   result.append((name,length,h.hexdigest()))
 return result
base=json.loads((recipe/'browser-entry/archives-quit.lock.json').read_text())
proof=[]
for lib,expected in [('liblagom-web.a',['Document.cpp.o','FormAssociatedElement.cpp.o']),('liblagom-webview.a',['Engine.cpp.o','NativeView.cpp.o'])]:
 row=next(r for r in base if Path(r['path']).name==lib);old=w/row['path'];new=out/lib
 assert digest(old)==row['sha256']
 a=members(old);b=members(new)
 assert [x[0] for x in a]==[x[0] for x in b]
 changed=[x[0] for x,y in zip(a,b) if x!=y]
 assert sorted(changed)==expected,changed
 proof.append({'archive':lib,'base_sha256':digest(old),'derivative_sha256':digest(new),'member_count':len(a),'changed_members':changed})
save('archive-member-preservation.json',proof)
before=set((w/'build/x86_64-browser-entry-quit/undefined.txt').read_text().splitlines())
after=set((out/'undefined.txt').read_text().splitlines())
save('import-delta.json',{'before_count':len(before),'after_count':len(after),'added':sorted(after-before),'removed':sorted(before-after)})
source_files=[recipe/'browser'/n for n in ('NativeView.cpp','NativeView.h','include/aluminos/interaction-v1.h')]
source_files += [recipe/'browser-entry'/n for n in ('entry.cpp','entry.h')]
source_files += [here/'build.py',here/'freeze.py',here/'abi-probe.cpp']
source_files += [w/'native-source/ladybird'/n for n in ('Libraries/LibWeb/DOM/Document.cpp','Libraries/LibWeb/HTML/FormAssociatedElement.cpp','Libraries/AluminOSBrowser/Engine.cpp')]
save('inputs.lock.json',[{'path':str(p),'sha256':digest(p)} for p in source_files])
save('artifacts.json',[{'path':str(p),'bytes':p.stat().st_size,'sha256':digest(p)} for p in [out/'liblagom-web.a',out/'liblagom-webview.a',out/'libaluminos-browser-interaction-entry.a',out/'interaction-closure.o']])
save('base-lock-preservation.json',[{'path':str(p),'sha256':digest(p)} for p in [recipe/'browser-entry/archives-quit.lock.json',recipe/'browser-entry/quit-integration.lock.json',recipe/'browser-entry/resources.lock.json']])
print('Preserved all other LibWeb/LibWebView members; derivative pins frozen')
