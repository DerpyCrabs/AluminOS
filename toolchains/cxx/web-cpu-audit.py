#!/usr/bin/env python3
"""Audit added CPU libraries without pretending the unported transport links."""
import hashlib,json,os,re,socket,subprocess,sys
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862':raise SystemExit('Spark 2 only')
a=sys.argv[1]
if a not in ('aarch64','x86_64'):raise SystemExit('Bad architecture')
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')));b=w/f'build/{a}-browser';s=w/f'sysroots/{a}/usr/lib';l=w/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
out=w/f'logs/web-cpu/{a}-audit';out.mkdir(parents=True,exist_ok=True)
engine=sorted((b/'lib').glob('*.a'))
assert not any('ipc' in p.name for p in engine)
# Use real installed static libraries, excluding duplicate alternate JXL builds.
deps=sorted(p for p in s.rglob('*.a') if p.name not in ('libjxl_dec.a','libjxl-internal.a','libjxl_dec-internal.a','libskia-raster-core.a','libc++experimental.a') and not p.is_symlink())
manifest=[]
for p in engine+deps:
 text=subprocess.check_output([str(l/'llvm-readobj'),'--file-headers',str(p)],text=True)
 machines=re.findall(r'Machine: (\S+)',text);types=re.findall(r'Type: (\S+)',text)
 expected='EM_AARCH64' if a=='aarch64' else 'EM_X86_64'
 assert machines and all(x==expected for x in machines) and all(x=='Relocatable' for x in types),str(p)
 manifest.append(dict(path=str(p),sha256=hashlib.sha256(p.read_bytes()).hexdigest(),bytes=p.stat().st_size,members=len(machines)))
(out/'archives.json').write_text(json.dumps(manifest,indent=2)+'\n')
for name in ('gfx','http','media'):
 root=b/f'lib/liblagom-{name}.a';assert root.exists(),str(root)
 cmd=[str(l/'ld.lld'),'-static','--no-undefined','--error-limit=0','--whole-archive',str(root),'--no-whole-archive','--start-group',*map(str,engine+deps),'--end-group','-e','aluminos_browser_entry','-o',str(out/(name+'.elf'))]
 p=subprocess.run(cmd,capture_output=True,text=True);text=p.stdout+p.stderr
 (out/f'{name}-command.json').write_text(json.dumps(cmd,indent=2)+'\n');(out/f'{name}-link.log').write_text(text);(out/f'{name}-link.status').write_text(str(p.returncode)+'\n')
 unresolved=sorted(set(re.findall(r'undefined symbol: (.+)',text)))
 assert all(v.startswith('aluminos_libc_') or 'IPC::' in v for v in unresolved), unresolved
 assert p.returncode!=0 and unresolved and 'duplicate symbol:' not in text and 'incompatible with' not in text,text
 for label,items in [('personality',[v for v in unresolved if v.startswith('aluminos_libc_')]),('remaining',[v for v in unresolved if not v.startswith('aluminos_libc_')])]:
  (out/f'{name}-{label}.txt').write_text('\n'.join(items)+'\n')
 print(a,name,'strict link exit',p.returncode,'personality',sum(v.startswith('aluminos_libc_') for v in unresolved),'other',sum(not v.startswith('aluminos_libc_') for v in unresolved))
assert not list((w/f'sysroots/{a}').rglob('*.so*'))
for dep in ('png','webp','jpeg','avif','jxl','highway','woff2','brotli'):
 cmds=json.loads((w/f'build/{a}-{dep}/compile_commands.json').read_text())
 for c in cmds:
  command=c.get('command') or ' '.join(c['arguments'])
  assert f'--target={a}-unknown-aluminos' in command and ' -I/usr/include' not in command and '-D__linux' not in command,(dep,command)
print(a,len(engine),'engine archives;',len(deps),'dependency archives; native ELF, command and no-shared-object checks passed')
