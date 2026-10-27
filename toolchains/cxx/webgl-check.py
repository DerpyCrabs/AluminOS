#!/usr/bin/env python3
"""Focused generated-code/compile gate; runtime DOM assertions remain a boot test."""
import os,socket,sys,json
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862': raise SystemExit('Spark 2 only')
a=sys.argv[1]; w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
b=w/f'build/{a}-browser'
assert 'ENABLE_WEBGL:BOOL=OFF' in (b/'CMakeCache.txt').read_text(), 'WebGL is not explicitly disabled'
for name in ['HTMLCanvasElementPrototype.cpp','OffscreenCanvasPrototype.cpp','IntrinsicDefinitions.cpp','WindowExposedInterfaces.cpp','DedicatedWorkerExposedInterfaces.cpp']:
 text=(b/'Libraries/LibWeb/Bindings'/name).read_text()
 text='\n'.join(line for line in text.splitlines() if not line.startswith('using namespace '))
 assert 'WebGL' not in text, name+' still references WebGL'
for name in ['HTMLCanvasElementPrototype.cpp','OffscreenCanvasPrototype.cpp']:
 text=(b/'Libraries/LibWeb/Bindings'/name).read_text()
 assert 'JS::js_null()' in text and 'get_context(' in text, name+' missing real nullable context binding'
commands=json.loads((b/'compile_commands.json').read_text())
assert not any('/WebGL/' in c['file'] for c in commands), 'WebGL implementation selected'
objects=list((b/'Libraries/LibWeb/CMakeFiles/AluminOSWebCanvas.dir').rglob('*.o'))
assert len(objects)==4, f'Expected two real canvases and their bindings, found {len(objects)}'
print(a+': WebGL disabled, absent generated exposure/implementation, nullable canvas bindings and four real canvas objects compiled; no runtime claim')
