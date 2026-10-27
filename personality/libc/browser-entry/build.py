#!/usr/bin/env python3
"""Spark2 only; compile ONE entry, reuse pinned x86 archives; no engine rebuild."""
import argparse, hashlib, json, os, re, shlex, socket, subprocess
from pathlib import Path
if socket.gethostname().split('.')[0] != 'spark-a862':
    raise SystemExit('Spark2 only')
w = Path.home() / 'Projects/AluminOS-cxx-entry'
here = Path(__file__).resolve().parent
parser = argparse.ArgumentParser()
parser.add_argument('--variant', choices=['original', 'fine', 'native-memory', 'quit'], default='original')
a = parser.parse_args()
suffix = '' if a.variant == 'original' else '-' + a.variant
out = w / ('build/x86_64-browser-entry' + suffix)
out.mkdir(exist_ok=True)
llvm = w / 'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH'] = str(w / 'host/usr/lib/aarch64-linux-gnu')
for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'): os.environ.pop(key, None)
def digest(p): return hashlib.file_digest(p.open('rb'), 'sha256').hexdigest()
def run(name, args, check=True):
    args = list(map(str, args))
    (out / (name+'.command.json')).write_text(json.dumps(args, indent=2)+'\n')
    p = subprocess.run(args, cwd=w/'build/x86_64-browser', stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    (out/(name+'.log')).write_text(p.stdout)
    (out/(name+'.status')).write_text(str(p.returncode)+'\n')
    if check and p.returncode: raise SystemExit(p.stdout)
    return p
lib = w/'build/x86_64-browser/lib'
syslib = w/'sysroots/x86_64/usr/lib'
archives = sorted(lib.glob('*.a')) + sorted(p for p in syslib.rglob('*.a') if not p.is_symlink() and p.name not in ('libjxl_dec.a','libjxl-internal.a','libjxl_dec-internal.a','libskia-raster-core.a','libc++experimental.a'))
if a.variant != 'original':
    replacements = {name: w/'build/x86_64-native-entry-sections-04'/name for name in ('libc.a','liblagom-ak.a','libicuuc.a')}
    expected = {'libc.a':'50ed7a27755b12dcfe260539a446aa77bb8ea4d194006cb401ef6f925af15b93', 'liblagom-ak.a':'e11dde3b6a0903467eb1883930aeb527ab3a4c9818676fcbc72386947283826e', 'libicuuc.a':'cf3d3d541ba7d2522a0efe6a92e4fe8b2ac0ac2fc53004ba89fa73be81b73672'}
    for name, path in replacements.items():
        if digest(path) != expected[name]: raise SystemExit('Fine-section pin mismatch: '+name)
    if a.variant in ('native-memory', 'quit'):
        replacements['liblagom-core.a'] = w/'build/x86_64-native-memory/liblagom-core.a'
    if a.variant == 'quit':
        replacements['liblagom-webview.a'] = w/'build/x86_64-browser-quit/liblagom-webview.a'
    archives = [replacements.get(p.name, p) for p in archives]
manifest = [{'path':str(p.relative_to(w)), 'bytes':p.stat().st_size,'sha256':digest(p)} for p in archives]
lock = here/('archives' + suffix + '.lock.json')
if lock.exists() and json.loads(lock.read_text()) != manifest: raise SystemExit('Pinned archive inputs changed')
(out/'archives.lock.json').write_text(json.dumps(manifest, indent=2)+'\n')
commands = json.loads((w/'build/x86_64-browser/compile_commands.json').read_text())
base = next(c for c in commands if c['file'].endswith('/AluminOSBrowser/Engine.cpp'))
args = shlex.split(base['command']); flags=[]; i=0
while i<len(args):
    if args[i] in ('-o','-c'): i+=2
    else: flags.append(args[i]); i+=1
# Shared C header supplies the coordinated queue query declaration.
flags[1:1] = ['-I' + str(here.parent/'browser/include')]
run('compile', [*flags, '-ffunction-sections','-fdata-sections','-fno-color-diagnostics','-c',here/'entry.cpp','-o',out/'entry.o'])
run('archive',[llvm/'llvm-ar','rcsD',out/'libaluminos-browser-entry.a',out/'entry.o'])
run('entry-header',[llvm/'llvm-readelf','-h',out/'entry.o'])
roots = re.findall(r'uint32_t (aluminos_browser_entry_v1_\w+)\(', (here/'entry.h').read_text())
roots += ['aluminos_browser_v1_response_headers','aluminos_browser_v1_response_chunk','aluminos_browser_v1_response_finish','aluminos_libc_tcb_layout_v1','aluminos_libc_construct_tcb_v1','aluminos_libc_publish_initial_tls_v1','_ZN5mlibc9init_libcEv']
rootargs = [a for r in roots for a in ('--undefined',r)]
group=['--start-group',out/'libaluminos-browser-entry.a',*archives,'--end-group']
run('closure',[llvm/'ld.lld','-r','--gc-sections',*rootargs,'--Map='+str(out/'closure.map'),*group,'-o',out/'browser-closure.o'])
run('symbols',[llvm/'llvm-nm','--undefined-only',out/'browser-closure.o'])
result=run('strict',[llvm/'ld.lld','-static','--no-undefined','--error-limit=0','--gc-sections',*rootargs,'-T',here/'image.ld','--Map='+str(out/'strict.map'),'--why-extract='+str(out/'why-extract.tsv'),*group,'-o',out/'browser.elf'],False)
undefined=sorted(set(re.findall(r'undefined symbol: (.+)',result.stdout)))
assert result.returncode and undefined, 'Expected honest unresolved inventory'
assert not any(s in result.stdout for s in ('duplicate symbol:', 'incompatible with', 'relocation out of range')), 'Additional link defects: inspect strict.log'
for name, symbols in {
 'undefined':undefined,
 'browser-imports':[s for s in undefined if s.startswith('aluminos_browser_v1_')],
 'libc-imports':[s for s in undefined if s.startswith('aluminos_libc_')],
 'other-imports':[s for s in undefined if not s.startswith(('aluminos_browser_v1_','aluminos_libc_'))]
}.items(): (out/(name+'.txt')).write_text('\n'.join(symbols)+'\n')
retained={}
for archive, member, section in re.findall(r'(/[^\n ]+\.a)\(([^)]+)\):\(([^)]+)\)',(out/'strict.map').read_text()):
    if section.startswith(('.debug','.rela','.comment','.llvm','.note')): continue
    retained.setdefault((archive,member),set()).add(section)
(out/'retained-sections.json').write_text(json.dumps([{'archive':a,'member':m,'sections':sorted(s)} for (a,m),s in sorted(retained.items())],indent=2)+'\n')
(out/'retained-libc.txt').write_text('\n'.join(m+' '+','.join(sorted(s)) for (a,m),s in sorted(retained.items()) if a.endswith('/libc.a'))+'\n')
(out/'summary.json').write_text(json.dumps({'host':socket.gethostname(),'target':'x86_64-unknown-aluminos','jobs':1,'roots':roots,'strict_exit':result.returncode,'undefined_count':len(undefined),'retained_members':len(retained),'execution_claim':False},indent=2)+'\n')
(out/'inputs.json').write_text(json.dumps([{'path':str(p),'sha256':digest(p)} for p in [here/'entry.cpp',here/'entry.h',here/'build.py',here/'image.ld',llvm/'clang++',llvm/'ld.lld',out/'entry.o']],indent=2)+'\n')
print('Compiled real browser entry; strict inventory:',len(undefined),'unresolved; output',out)
