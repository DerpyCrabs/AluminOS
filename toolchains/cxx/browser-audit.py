#!/usr/bin/env python3
"""Real archive provenance and strict, intentionally unresolved browser links."""
import hashlib, json, os, re, socket, subprocess, sys
from pathlib import Path
if socket.gethostname().split('.')[0] != 'spark-a862': raise SystemExit('Spark 2 only')
a=sys.argv[1]
if a not in ('aarch64','x86_64'): raise SystemExit('Bad arch')
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
l=w/'host/usr/lib/llvm-19/bin';os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
s=w/f'sysroots/{a}/usr/lib';b=w/f'build/{a}-browser';out=w/f'logs/browser/{a}/audit';out.mkdir(parents=True,exist_ok=True)
engine=sorted((b/'lib').glob('*.a'))
if len(engine)!=19: raise SystemExit(f'Expected 19 genuine Ladybird libraries, got {len(engine)}')
if any('ipc' in x.name.lower() for x in engine): raise SystemExit('Serialized IPC target unexpectedly built')
deps=[s/f'lib{x}.a' for x in ['simdutf','simdjson','tommath','icuuc','icui18n','icudata','crypto','ssl','z','xml2','sqlite3','SDL3','c++','c++abi','c']]
deps += [s/f'aluminos/libclang_rt.builtins-{a}.a',s/'aluminos/libskia-raster-fonts.a']
deps += [s/'aluminos'/f'lib{x}.a' for x in ('skshaper','skunicode_core','skunicode_icu')]
for name in ['expat','freetype','harfbuzz','harfbuzz-icu','harfbuzz-subset','fontconfig']:
    p=s/f'lib{name}.a'
    if p.exists(): deps.append(p)
manifest=[]
for p in engine+deps:
    if not p.exists(): raise SystemExit('Missing archive: '+str(p))
    info=subprocess.check_output([str(l/'llvm-readobj'),'--file-headers',str(p)],text=True)
    machines=re.findall(r'Machine: (\S+)',info);types=re.findall(r'Type: (\S+)',info)
    expected='EM_AARCH64' if a=='aarch64' else 'EM_X86_64'
    if not machines or any(x!=expected for x in machines) or any(x!='Relocatable' for x in types):
        raise SystemExit('Non-native relocatable member: '+str(p))
    manifest.append(dict(path=str(p),sha256=hashlib.file_digest(p.open('rb'),'sha256').hexdigest(),bytes=p.stat().st_size,members=len(machines),machine=expected))
(out/'archives.json').write_text(json.dumps(manifest,indent=2)+'\n')
syntax=sorted((b/'Libraries/LibWeb/CMakeFiles/AluminOSWebSyntax.dir').rglob('*.o'))
if len(syntax)!=8: raise SystemExit('Expected eight real LibWeb syntax objects')
bindings=sorted((b/'Libraries/LibWeb/CMakeFiles/AluminOSWebBindings.dir').rglob('*.o'))
if len(bindings)!=3: raise SystemExit('Expected three real encoding/binding objects')
(out/'web-bindings-objects.json').write_text(json.dumps([str(p.relative_to(b)) for p in bindings],indent=2)+'\n')
(out/'web-syntax-objects.json').write_text(json.dumps([str(p.relative_to(b)) for p in syntax],indent=2)+'\n')
for label,roots in [('js',[b/'lib/liblagom-js.a']),('engine',engine),('skia',[s/'aluminos/libskia-raster-fonts.a']),('sdl',[s/'libSDL3.a'])]:
    command=[str(l/'ld.lld'),'-static','--no-undefined','--error-limit=0','--whole-archive',*map(str,roots),'--no-whole-archive',
             '--start-group',*map(str,engine+deps),'--end-group','-e','aluminos_browser_entry','-o',str(out/(label+'.elf'))]
    p=subprocess.run(command,capture_output=True,text=True)
    log=p.stdout+p.stderr
    (out/(label+'-link-command.json')).write_text(json.dumps(command,indent=2)+'\n')
    (out/(label+'-link.log')).write_text(log)
    (out/(label+'-link.status')).write_text(str(p.returncode)+'\n')
    undefined=sorted(set(re.findall(r'undefined symbol: (.+)',log)))
    if p.returncode==0 or not undefined or 'duplicate symbol:' in log or 'incompatible with' in log:
        raise SystemExit('Unexpected link outcome: '+label)
    native=[x for x in undefined if x.startswith('aluminos_libc_')]
    other=[x for x in undefined if not x.startswith('aluminos_libc_')]
    (out/(label+'-personality-imports.txt')).write_text(''.join(x+'\n' for x in native))
    (out/(label+'-other-unresolved.txt')).write_text(''.join(x+'\n' for x in other))
    if label in ('js','engine','skia') and (other or not native):
        raise SystemExit('Unexpected non-personality link gap: '+label)
    print(f'{a} {label}: strict link exit {p.returncode}; {len(native)} personality imports, {len(other)} other unresolved')
if list((w/f'sysroots/{a}').rglob('*.so*')): raise SystemExit('Target shared object detected')
commands=json.loads((b/'compile_commands.json').read_text())
for c in commands:
    text=c.get('command') or ' '.join(c['arguments'])
    if f'--target={a}-unknown-aluminos' not in text or '-D__linux' in text or ' -I/usr/include' in text or ' -isystem /usr/include' in text:
        raise SystemExit('Foreign compilation flags: '+text)
for path in (w/f'build/{a}-skia-fonts').rglob('*.ninja'):
    if re.search(r'(?:-I|-isystem ?)/usr/include',path.read_text()):
        raise SystemExit('Host include in Skia rule: '+str(path))
for name in ('c-driver','cxx-driver'):
    driver=(w/f'build/{a}-skia-fonts'/name).read_text()
    if f'--target={a}-unknown-aluminos' not in driver or '-nostdinc' not in driver:
        raise SystemExit('Missing explicit native compiler identity')
print(f'{a}: {len(engine)} Ladybird archives, {len(deps)} dependency archives, {len(syntax)} syntax + {len(bindings)} WebIDL objects; target-only command/header checks passed')
