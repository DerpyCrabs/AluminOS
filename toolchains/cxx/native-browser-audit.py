#!/usr/bin/env python3
"""Strict whole-archive link inventory, deliberately retaining unresolved imports."""
import hashlib,json,os,re,socket,subprocess,sys
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862': raise SystemExit('Spark 2 only')
a=sys.argv[1]
if a not in ('aarch64','x86_64'): raise SystemExit('Invalid target')
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
b=w/f'build/{a}-browser';s=w/f'sysroots/{a}/usr/lib';l=w/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
out=w/f'logs/native-browser/{a}-audit';out.mkdir(parents=True,exist_ok=True)
engine=sorted((b/'lib').glob('*.a'))
assert not any('ipc' in p.name.lower() for p in engine)
deps=sorted(p for p in s.rglob('*.a') if p.name not in ('libjxl_dec.a','libjxl-internal.a','libjxl_dec-internal.a','libskia-raster-core.a','libc++experimental.a') and not p.is_symlink())
manifest=[]
for p in engine+deps:
    info=subprocess.check_output([str(l/'llvm-readobj'),'--file-headers',str(p)],text=True)
    machines=re.findall(r'Machine: (\S+)',info);types=re.findall(r'Type: (\S+)',info)
    assert machines and all(x==('EM_AARCH64' if a=='aarch64' else 'EM_X86_64') for x in machines)
    assert all(x=='Relocatable' for x in types)
    manifest.append(dict(path=str(p),sha256=hashlib.file_digest(p.open('rb'),'sha256').hexdigest(),bytes=p.stat().st_size,members=len(machines)))
(out/'archives.json').write_text(json.dumps(manifest,indent=2)+'\n')
for name in ('web','webview'):
    root=b/f'lib/liblagom-{name}.a';assert root.exists(),str(root)
    cmd=[str(l/'ld.lld'),'-static','--no-undefined','--error-limit=0','--whole-archive',str(root),'--no-whole-archive','--start-group',*map(str,engine+deps),'--end-group','-e','aluminos_browser_entry','-o',str(out/(name+'.elf'))]
    p=subprocess.run(cmd,capture_output=True,text=True);log=p.stdout+p.stderr
    (out/f'{name}-command.json').write_text(json.dumps(cmd,indent=2)+'\n')
    (out/f'{name}-link.log').write_text(log)
    (out/f'{name}-link.status').write_text(str(p.returncode)+'\n')
    unresolved=sorted(set(re.findall(r'undefined symbol: (.+)',log)))
    assert p.returncode and unresolved and 'duplicate symbol:' not in log and 'incompatible with' not in log, log
    categories={'personality':[], 'browser-native':[], 'remaining':[]}
    for symbol in unresolved:
        category='personality' if symbol.startswith('aluminos_libc_') else 'browser-native' if symbol.startswith('aluminos_browser_v1_') else 'remaining'
        categories[category].append(symbol)
    for label,symbols in categories.items(): (out/f'{name}-{label}.txt').write_text('\n'.join(symbols)+'\n')
    print(a,name,'strict link exit',p.returncode,{k:len(v) for k,v in categories.items()},flush=True)
assert not list((w/f'sysroots/{a}').rglob('*.so*'))
for c in json.loads((b/'compile_commands.json').read_text()):
    command=c.get('command') or ' '.join(c['arguments'])
    assert f'--target={a}-unknown-aluminos' in command
    assert not re.search(r'-D__linux|(?:-I|-isystem ?)/usr/include',command),command
print('Native ELF and target-only command checks passed; inventories are NOT a passing executable link.')
