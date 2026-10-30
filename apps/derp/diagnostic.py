#!/usr/bin/env python3
"""Install observability only in an ignored dedicated reference frontend copy."""
from pathlib import Path
import sys
path=Path(sys.argv[1]).resolve()
if 'artifacts' not in path.parts or path.name!='index.html':
    raise SystemExit('requires dedicated artifacts reference index.html')
backup=path.with_name('index.before-diagnostic.html')
original=backup.read_bytes() if backup.exists() else path.read_bytes()
if not backup.exists(): backup.write_bytes(original)
script=b'''<script>
function derpFailure(message){globalThis.__derpFailure=message;document.title=message}
for(const method of ['error','warn','log']){const prior=console[method];console[method]=function(...args){derpFailure('DERP CONSOLE '+args.map(String).join(' '));return prior.apply(console,args)}};
window.addEventListener('load',()=>{document.title=globalThis.__derpFailure||'DERP LOAD root='+document.getElementById('root').childNodes.length+' module='+globalThis.__derpEvaluated});
window.addEventListener('error',e=>{derpFailure('DERP ERROR '+e.message+' at '+e.filename+':'+e.lineno)});
window.addEventListener('unhandledrejection',e=>{derpFailure('DERP REJECTION '+String(e.reason)+(e.reason&&e.reason.stack?' '+e.reason.stack:''))});
</script>'''
if original.count(b'<head>')!=1: raise SystemExit('unexpected frontend document')
path.write_bytes(original.replace(b'<head>',b'<head>'+script,1))

# Mark module evaluation without replacing app logic or catching its exceptions.
import re
for name in re.findall(rb'<script[^>]+src="(/assets/[^" ]+\.js)"',original):
    module=path.parent/name.decode().lstrip('/')
    saved=module.with_suffix('.js.before-diagnostic')
    data=saved.read_bytes() if saved.exists() else module.read_bytes()
    if not saved.exists(): saved.write_bytes(data)
    data=data.replace(b'ht(z4);export',b"const __derpFiber=ht(z4);__derpFiber.addObserver(exit=>{derpFailure('DERP FIBER '+String(exit.cause||exit))});export",1)
    module.write_bytes(data+b'\n;globalThis.__derpEvaluated=true;\n')
