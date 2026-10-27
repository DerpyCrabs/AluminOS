#!/usr/bin/env python3
"""Spark2 only: derivative NativeView/Engine/entry, frozen inputs untouched."""
import hashlib,json,os,shlex,shutil,socket,subprocess,re,gzip,difflib
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862': raise SystemExit('Spark2 only')
w=Path.home()/'Projects/AluminOS-cxx-entry';here=Path(__file__).resolve().parent
out=w/'build/x86_64-browser-interaction';out.mkdir(exist_ok=True)
llvm=w/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for k in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):os.environ.pop(k,None)
def digest(p):return hashlib.file_digest(p.open('rb'),'sha256').hexdigest()
def save(n,x):(out/n).write_text(json.dumps(x,indent=2)+'\n')
def run(n,args,check=True):
 args=list(map(str,args));save(n+'.command.json',args)
 p=subprocess.run(args,cwd=w/'build/x86_64-browser',text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/(n+'.log')).write_text(p.stdout);(out/(n+'.status')).write_text(str(p.returncode)+'\n')
 if check and p.returncode:raise SystemExit(p.stdout)
 return p
recipe=w/'recipe/personality/libc'
if (here/'inputs.lock.json').exists():
 for item in json.loads((here/'inputs.lock.json').read_text()):
  if digest(Path(item['path']))!=item['sha256']:raise SystemExit('Derivative source pin mismatch: '+item['path'])
lock=json.loads((recipe/'browser-entry/archives-quit.lock.json').read_text())
for row in lock:
 if digest(w/row['path'])!=row['sha256']:raise SystemExit('Frozen base input mismatch: '+row['path'])
source=out/'source/Libraries/AluminOSBrowser';source.mkdir(parents=True,exist_ok=True)
# Overlay is isolated: do not copy into native-source or modify existing archives.
for name in ('NativeView.cpp','NativeView.h','include/aluminos/interaction-v1.h'):
 target=source/name;target.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(recipe/'browser'/name,target)
commands=json.loads((w/'build/x86_64-browser/compile_commands.json').read_text())
def compile(n,original,src):
 suffix=original if original.startswith('/') else '/AluminOSBrowser/'+original
 c=next(c for c in commands if c['file'].endswith(suffix))
 args=shlex.split(c['command']);flags=[];i=1
 while i<len(args):
  if args[i] in ('-c','-o'):i+=2
  else:flags.append(args[i]);i+=1
 return run('compile-'+n,[args[0],'-I'+str(out/'source/Libraries'),'-I'+str(source/'include'),'-I'+str(recipe/'browser/include'),*flags,'-ffunction-sections','-fdata-sections','-fno-color-diagnostics','-c',src,'-o',out/(n+'.o')])
# Small platform notifications only; preserve all upstream editing algorithms.
prior_source_pins=json.loads((out/'libweb-source-pins.json').read_text()) if (out/'libweb-source-pins.json').exists() else []
patches=[]; source_pins=[]
for rel in ('Libraries/LibWeb/DOM/Document.cpp','Libraries/LibWeb/HTML/FormAssociatedElement.cpp'):
 original=w/'native-source/ladybird'/rel
 old=original.read_text(); new=old
 if rel.endswith('/Document.cpp'):
  new=new.replace('namespace Web::DOM {', '#ifdef AK_OS_ALUMINOS\nnamespace AluminOSBrowser { void notify_native_focus_change(Web::DOM::Document&); }\n#endif\n\nnamespace Web::DOM {',1)
  needle='    GC::Ptr old_focused_area = m_focused_area;'
  assert new.count(needle)==1
  new=new.replace(needle, '#ifdef AK_OS_ALUMINOS\n    AluminOSBrowser::notify_native_focus_change(*this);\n#endif\n'+needle)
 else:
  new=new.replace('namespace Web::HTML {', '#ifdef AK_OS_ALUMINOS\nnamespace AluminOSBrowser { void notify_native_control_change(Web::HTML::FormAssociatedTextControlElement&); }\n#endif\n\nnamespace Web::HTML {',1)
  for signature in ('void FormAssociatedTextControlElement::relevant_value_was_changed()','void FormAssociatedTextControlElement::selection_was_changed()'):
   needle=signature+'\n{'; assert new.count(needle)==1
   new=new.replace(needle,needle+'\n#ifdef AK_OS_ALUMINOS\n    AluminOSBrowser::notify_native_control_change(*this);\n#endif')
  needle='    m_selection_start = new_selection_start;'
  assert new.count(needle)==1
  new=new.replace(needle, '#ifdef AK_OS_ALUMINOS\n    if (was_modified || m_selection_direction != direction)\n        AluminOSBrowser::notify_native_control_change(*this);\n#endif\n'+needle)
 if rel.endswith('/FormAssociatedElement.cpp'):
  # Pinned handle_insert subtracts total length before deleting the selection,
  # underflowing when a script value already exceeds maxlength. Fix the actual
  # range-edit algorithm for replacement/paste, without bypassing edit events.
  needle='        auto remaining_length = *max_length - text_node->length_in_utf16_code_units();'
  assert new.count(needle)==1
  new=new.replace(needle, '''        auto length = text_node->length_in_utf16_code_units();
        auto selected = min(static_cast<size_t>(selection_end() - selection_start()), length);
        auto retained_length = length - selected;
        auto remaining_length = *max_length > retained_length ? *max_length - retained_length : 0;''')
 target=out/'source'/rel;target.parent.mkdir(parents=True,exist_ok=True);target.write_text(new)
 source_pins.append({'path':str(original),'before':digest(original),'after':digest(target)})
 patches.extend(difflib.unified_diff(old.splitlines(True),new.splitlines(True),fromfile='a/'+rel,tofile='b/'+rel))
 old_pin=next((p for p in prior_source_pins if p['path']==str(original)),None)
 name=Path(rel).name
 if old_pin==source_pins[-1] and (out/(name+'.o')).exists() and (out/('compile-'+name+'.status')).read_text().strip()=='0':
  print('Reusing unchanged previously compiled overlay object:',name,flush=True)
 else:
  compile(name,'/'+rel.removeprefix('Libraries/'),target)
save('libweb-source-pins.json',source_pins)
(out/'native-edit-notifications.patch').write_text(''.join(patches))
compile('NativeView.cpp','NativeView.cpp',source/'NativeView.cpp')
# NativeView layout changed: its allocating caller MUST be rebuilt as well.
compile('Engine.cpp','Engine.cpp',w/'native-source/ladybird/Libraries/AluminOSBrowser/Engine.cpp')
compile('entry','Engine.cpp',recipe/'browser-entry/entry.cpp')
compile('abi-probe','Engine.cpp',here/'abi-probe.cpp')
archives=[w/r['path'] for r in lock]
base=next(p for p in archives if p.name=='liblagom-webview.a')
replacement=out/base.name;shutil.copyfile(base,replacement)
run('archive',[llvm/'llvm-ar','rD',replacement,out/'NativeView.cpp.o',out/'Engine.cpp.o'])
run('index',[llvm/'llvm-ar','sD',replacement])
run('entry-archive',[llvm/'llvm-ar','rcsD',out/'libaluminos-browser-interaction-entry.a',out/'entry.o'])
web_base=next(p for p in archives if p.name=='liblagom-web.a')
web_replacement=out/web_base.name;shutil.copyfile(web_base,web_replacement)
run('web-archive',[llvm/'llvm-ar','rD',web_replacement,out/'Document.cpp.o',out/'FormAssociatedElement.cpp.o'])
run('web-index',[llvm/'llvm-ar','sD',web_replacement])
archives=[replacement if p==base else web_replacement if p==web_base else p for p in archives]
roots=re.findall(r'uint32_t (aluminos_browser_entry_v1_\w+)\(', (recipe/'browser-entry/entry.h').read_text())
roots+=['aluminos_browser_v1_response_headers','aluminos_browser_v1_response_chunk','aluminos_browser_v1_response_finish','aluminos_libc_tcb_layout_v1','aluminos_libc_construct_tcb_v1','aluminos_libc_publish_initial_tls_v1','_ZN5mlibc9init_libcEv']
rootargs=[x for r in roots for x in ('-u',r)]
group=['--start-group',out/'libaluminos-browser-interaction-entry.a',*archives,'--end-group']
run('closure',[llvm/'ld.lld','-r','--gc-sections',*rootargs,*group,'-o',out/'interaction-closure.o'])
r=run('strict',[llvm/'ld.lld','-static','--no-undefined','--error-limit=0','--gc-sections',*rootargs,'-T',recipe/'browser-entry/image.ld','--Map='+str(out/'strict.map'),*group,'-o',out/'interaction.elf'],False)
missing=sorted(set(re.findall(r'undefined symbol: (.+)',r.stdout)))
assert r.returncode and missing and 'duplicate symbol:' not in r.stdout
(out/'undefined.txt').write_text('\n'.join(missing)+'\n')
(out/'interaction-imports.txt').write_text('\n'.join(s for s in missing if s.startswith('aluminos_browser_v1_interaction_'))+'\n')
for row in lock: assert digest(w/row['path'])==row['sha256']
old_members=subprocess.check_output([str(llvm/'llvm-ar'),'t',str(base)],text=True).splitlines()
assert old_members==subprocess.check_output([str(llvm/'llvm-ar'),'t',str(replacement)],text=True).splitlines()
changed=[]
for member in old_members:
 if subprocess.check_output([str(llvm/'llvm-ar'),'p',str(base),member])!=subprocess.check_output([str(llvm/'llvm-ar'),'p',str(replacement),member]):changed.append(member)
assert sorted(changed)==['Engine.cpp.o','NativeView.cpp.o']
save('preservation.json',{'changed_members':changed,'base_archive':str(base),'base_sha256':digest(base),'derivative_sha256':digest(replacement),'all_frozen_archives_unchanged':True})
derivative_manifest=[{'path':str(p.relative_to(w)),'bytes':p.stat().st_size,'sha256':digest(p)} for p in archives]
if (here/'archives.lock.json').exists():
 assert json.loads((here/'archives.lock.json').read_text())==derivative_manifest,'Derivative archive pin mismatch'
save('archives.lock.json',derivative_manifest)
inputs=[recipe/'browser-entry/entry.cpp',recipe/'browser-entry/entry.h',here/'build.py',*[(source/n) for n in ('NativeView.cpp','NativeView.h','include/aluminos/interaction-v1.h')]]
save('inputs.json',[{'path':str(p),'sha256':digest(p)} for p in inputs])
save('summary.json',{'target':'x86_64-unknown-aluminos','jobs':1,'undefined_count':len(missing),'rebuilt_members':changed+['Document.cpp.o','FormAssociatedElement.cpp.o'],'execution_claim':False})
with gzip.GzipFile(filename=str(out/'strict.map.gz'),mode='wb',mtime=0) as f:f.write((out/'strict.map').read_bytes())
print('Genuine x86 interaction derivative compiled; strict unresolved:',len(missing))
