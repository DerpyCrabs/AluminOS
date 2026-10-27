#!/usr/bin/env python3
"""Spark2: combine frozen Interaction LibWeb with current visible/refreshed view.
No original archive/source is overwritten. Rebuild all three NativeView-layout
consumers, including the entry's inlined queue accessor; freeze exact inputs.
"""
import hashlib,json,os,shlex,shutil,socket,subprocess,sys
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-a862'
w=Path.home()/'Projects/AluminOS-cxx-entry'
out=Path(sys.argv[1]);out.mkdir()
current=Path(sys.argv[2])
prior=w/'build/x86_64-browser-interaction'
base=Path('/tmp/aluminos-browser-refresh-01/inputs')
llvm=w/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def run(name,args):
 args=list(map(str,args));(out/(name+'.command.json')).write_text(json.dumps(args,indent=2)+'\n')
 p=subprocess.run(args,cwd=w/'build/x86_64-browser',capture_output=True,text=True)
 (out/(name+'.log')).write_text(p.stdout+p.stderr)
 assert p.returncode==0,(name,p.stderr)
 return p.stdout
# Authenticate preserved Interaction archives against their original handoff.
artifacts=json.loads((prior/'artifacts.json').read_text())
for p in [prior/'liblagom-web.a',prior/'libaluminos-browser-interaction-entry.a']:
 record=next(r for r in artifacts if r['path']==str(p));assert sha(p)==record['sha256']
overlay=out/'source/Libraries/AluminOSBrowser';overlay.mkdir(parents=True)
for name in ['NativeView.cpp','NativeView.h','include/aluminos/interaction-v1.h']:
 dest=overlay/name;dest.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(current/name,dest)
assert 'set_system_visibility_state' in (overlay/'NativeView.cpp').read_text()
assert 'm_paint_refresh_timer' in (overlay/'NativeView.h').read_text()
commands=json.loads((w/'build/x86_64-browser/compile_commands.json').read_text())
for name in ['NativeView.cpp','Engine.cpp']:
 row=next(c for c in commands if c['file'].endswith('/AluminOSBrowser/'+name))
 args=shlex.split(row['command']);flags=[];i=1
 while i<len(args):
  if args[i] in ('-c','-o'):i+=2
  else:flags.append(args[i]);i+=1
 source=overlay/name
 if name=='Engine.cpp':shutil.copyfile(row['file'],source)
 run('compile-'+name,[args[0],'-I'+str(out/'source/Libraries'),'-I'+str(overlay/'include'),*flags,'-ffunction-sections','-fdata-sections','-c',source,'-o',out/(name+'.o')])
archive=out/'liblagom-webview.a';shutil.copyfile(prior/archive.name,archive);archive.chmod(0o644)
run('archive',[llvm/'llvm-ar','rDs',archive,out/'NativeView.cpp.o',out/'Engine.cpp.o'])
# Reuse the streaming archive parser from the frozen evidence recipe without
# executing its finalization/main body.
script=(w/'recipe/toolchains/cxx/browser-interaction/freeze.py').read_text()
namespace={'hashlib':hashlib};exec(script[script.index('def members('):script.index('base=json.loads')],namespace)
a=namespace['members'](prior/archive.name);b=namespace['members'](archive)
assert [r[0] for r in a]==[r[0] for r in b]
changed=[x[0] for x,y in zip(a,b) if x!=y];assert sorted(changed)==['Engine.cpp.o','NativeView.cpp.o']
# NativeView is final: entry.cpp inlines input_event_queue() and other members.
# Reusing its old object after inserting a field causes an ODR/layout mismatch.
entry_source=out/'source/browser-entry';entry_source.mkdir()
for name in ['entry.cpp','entry.h']:shutil.copyfile(current.parent/'browser-entry'/name,entry_source/name)
args=json.loads((prior/'compile-entry.command.json').read_text());flags=[];i=1
while i<len(args):
 if args[i] in ('-c','-o'):i+=2
 else:flags.append(args[i]);i+=1
run('compile-entry',[args[0],'-I'+str(out/'source/Libraries'),'-I'+str(overlay/'include'),*flags,'-c',entry_source/'entry.cpp','-o',out/'entry.o'])
entry_archive=out/'libaluminos-browser-interaction-entry.a'
shutil.copyfile(prior/entry_archive.name,entry_archive);entry_archive.chmod(0o644)
run('entry-archive',[llvm/'llvm-ar','rDs',entry_archive,out/'entry.o'])
before=namespace['members'](prior/entry_archive.name);after=namespace['members'](entry_archive)
assert [r[0] for r in before]==[r[0] for r in after]
assert [x[0] for x,y in zip(before,after) if x!=y]==['entry.o']
inputs=out/'inputs';shutil.copytree(base,inputs)
replacements={'liblagom-webview.a':archive,'liblagom-web.a':prior/'liblagom-web.a','libaluminos-browser-entry.a':entry_archive}
manifest=json.loads((inputs/'inputs-manifest.json').read_text())
for row in manifest:
 name=row['name']
 if name in replacements:
  path=inputs/name;path.chmod(0o644);shutil.copyfile(replacements[name],path);path.chmod(0o444)
  row.update(source=str(replacements[name]),recorded_source=row.get('source'),sha256=sha(path),bytes=path.stat().st_size)
 assert sha(inputs/name)==row['sha256']
p=inputs/'inputs-manifest.json';p.chmod(0o644);p.write_text(json.dumps(manifest,indent=2)+'\n');p.chmod(0o444)
(out/'provenance.json').write_text(json.dumps({'base':str(base),'interaction':str(prior),'changed_webview_members':changed,'source':{str(p.relative_to(out)):sha(p) for p in (out/'source').rglob('*') if p.is_file()},'replacements':{name:{'source':str(p),'sha256':sha(p)} for name,p in replacements.items()}},indent=2)+'\n')
print(inputs)
