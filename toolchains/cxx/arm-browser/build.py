#!/usr/bin/env python3
"""Spark1 bounded genuine ARM derivative; serial compilation, no upstream rebuild."""
import hashlib,json,os,shlex,shutil,socket,subprocess,sys
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3','Spark1 only'
w=Path.home()/'Projects/AluminOS-cxx-arm/browser-base'
here=Path(__file__).resolve().parent
out=Path(sys.argv[1]).resolve();out.mkdir()
llvm=w/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for k in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):os.environ.pop(k,None)
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def save(n,v):(out/n).write_text(json.dumps(v,indent=2)+'\n')
def run(n,args,check=True,cwd=None):
 args=list(map(str,args));save(n+'.command.json',args)
 r=subprocess.run(args,cwd=cwd or w/'build/aarch64-browser',stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
 (out/(n+'.log')).write_text(r.stdout);(out/(n+'.status')).write_text(str(r.returncode)+'\n')
 if check and r.returncode:raise SystemExit(r.stdout)
 return r.stdout
source=out/'source';overlay=source/'Libraries/AluminOSBrowser'
shutil.copytree(here/'adapter',overlay)
shutil.copyfile(here/'entry.cpp',source/'entry.cpp');shutil.copyfile(here/'entry.h',source/'entry.h')
for rel in ['Libraries/LibCore/AnonymousBuffer.cpp','Libraries/LibWeb/DOM/Document.cpp','Libraries/LibWeb/HTML/FormAssociatedElement.cpp']:
 p=source/rel;p.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(w/'native-source/ladybird'/rel,p)
run('editing-patch',['patch','--directory',source,'-p1','--batch','--forward','-i',here/'native-edit-notifications.patch'])
run('memory-patch',['patch','--directory',source,'-p1','--batch','--fuzz=0','--forward','-i',here/'anonymous-buffer.patch'])
oldroot='/home/crab/Projects/AluminOS-cxx-entry'
commands=json.loads((w/'build/aarch64-browser/compile_commands.json').read_text())
objects={}
for name in ['CoreLoop.cpp','EventLoop.cpp','NativeView.cpp','Engine.cpp','Document.cpp','FormAssociatedElement.cpp','AnonymousBuffer.cpp','entry']:
 suffix='/'+(name if name!='entry' else 'Engine.cpp')
 row=next(c for c in commands if c['file'].endswith(suffix))
 args=shlex.split(row['command'].replace(oldroot,str(w)));flags=[];i=1
 while i<len(args):
  if args[i] in ('-c','-o'):i+=2
  else:flags.append(args[i]);i+=1
 src=source/'entry.cpp' if name=='entry' else source/'Libraries/LibCore/AnonymousBuffer.cpp' if name=='AnonymousBuffer.cpp' else overlay/name if name not in ('Document.cpp','FormAssociatedElement.cpp') else source/('Libraries/LibWeb/DOM/' if name=='Document.cpp' else 'Libraries/LibWeb/HTML/')/name
 obj=out/(name+'.o');objects[name]=obj
 run('compile-'+name,[args[0],'-I'+str(source/'Libraries'),'-I'+str(overlay/'include'),*flags,'-ffunction-sections','-fdata-sections','-fno-color-diagnostics','-c',src,'-o',obj])
 run('header-'+name,[llvm/'llvm-readelf','-h',obj]);assert 'AArch64' in (out/('header-'+name+'.log')).read_text()
# Streaming archive comparison avoids repeated rescans of the full LibWeb archive.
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
preserve=[];replacements={}
for lib,names in [('liblagom-core.a',['AnonymousBuffer.cpp']),('liblagom-webview.a',['CoreLoop.cpp','EventLoop.cpp','NativeView.cpp','Engine.cpp']),('liblagom-web.a',['Document.cpp','FormAssociatedElement.cpp'])]:
 base=w/'build/aarch64-browser/lib'/lib;dest=out/lib;before=sha(base);shutil.copyfile(base,dest)
 run('archive-'+lib,[llvm/'llvm-ar','rDs',dest,*[objects[n] for n in names]])
 a,b=members(base),members(dest);assert [x[0] for x in a]==[x[0] for x in b]
 changed=[x[0] for x,y in zip(a,b) if x!=y]
 assert sorted(changed)==sorted(n+'.o' for n in names),(changed,names)
 assert sha(base)==before
 preserve.append(dict(base=str(base),base_sha256=before,sha256=sha(dest),changed_members=changed));replacements[lib]=dest
run('archive-entry',[llvm/'llvm-ar','rcsD',out/'libaluminos-browser-entry.a',objects['entry']])
replacements['libaluminos-browser-entry.a']=out/'libaluminos-browser-entry.a'
# Refresh the actual native thread/startup libc bridge from accepted source.
libc_base=w/'sysroots/aarch64/usr/lib/libc.a';libc_dest=out/'libc.a';shutil.copyfile(libc_base,libc_dest)
libc_objects=[]
for row in json.loads((here/'libc-commands.json').read_text()):
 name=Path(row['file']).name;obj=out/Path(row['output']).name
 args=shlex.split(row['command'].replace(oldroot,str(w)));flags=[];i=1
 while i<len(args):
  if args[i] in ('-c','-o','-MQ','-MF'):i+=2
  elif args[i]=='-MD':i+=1
  else:flags.append(args[i]);i+=1
 src=here/'libc-sysdeps'/name
 run('libc-compile-'+name,[args[0],'-I'+str(here/'libc-include'),'-I'+str(here/'libc-sysdeps/include'),*flags,'-ffunction-sections','-fdata-sections','-c',src,'-o',obj],cwd=w/'build/aarch64-libc')
 libc_objects.append(obj)
run('archive-libc',[llvm/'llvm-ar','rDs',libc_dest,*libc_objects])
a,b=members(libc_base),members(libc_dest);assert [r[0] for r in a]==[r[0] for r in b]
changed=[x[0] for x,y in zip(a,b) if x!=y];assert sorted(changed)==sorted(p.name for p in libc_objects)
preserve.append(dict(base=str(libc_base),base_sha256=sha(libc_base),sha256=sha(libc_dest),changed_members=changed))
replacements['libc.a']=libc_dest
# Use same ordered genuine dependency set as accepted x86, mapped to ARM paths.
records=[]
for row in json.loads((here/'base-archives.json').read_text()):
 p=w/row['path'];assert sha(p)==row['sha256'],str(p)
 records.append(dict(name=p.name,source=str(replacements.get(p.name,p)),base_source=str(p),base_sha256=row['sha256'],sha256=sha(replacements.get(p.name,p))))
records.insert(0,dict(name='libaluminos-browser-entry.a',source=str(replacements['libaluminos-browser-entry.a']),sha256=sha(replacements['libaluminos-browser-entry.a'])))
# This strict whole-archive inventory deliberately retains parent obligations.
roots=['aluminos_browser_entry_v1_initialize','aluminos_libc_thread_enter_v1']
roots += __import__('re').findall(r'uint32_t (aluminos_browser_entry_v1_\w+)\(', (here/'entry.h').read_text())
run('closure',[llvm/'ld.lld','-r','--gc-sections',*[v for r in roots for v in ('-u',r)],'--start-group',*[r['source'] for r in records],'--end-group','-o',out/'closure.o'])
run('undefined',[llvm/'llvm-nm','--undefined-only',out/'closure.o'])
save('preservation.json',preserve);save('inputs-manifest.json',records)
save('source-lock.json',{str(p.relative_to(out)):sha(p) for p in source.rglob('*') if p.is_file()})
save('tool-lock.json',{n:sha(llvm/n) for n in ('clang++','llvm-ar','ld.lld','llvm-readelf','llvm-nm')})
save('summary.json',dict(architecture='aarch64',jobs=1,execution_claim=False,libc_derivative=True,rebuilt=list(objects)))
print(out)
