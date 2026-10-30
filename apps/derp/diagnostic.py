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
for(const method of ['error','warn','log']){const prior=console[method];console[method]=function(...args){
  const text=args.map(String).join(' ');
  if(!text.startsWith('SharedWorker unavailable;') && (method!=='log'||/Error|Cause|ERROR/.test(text)))derpFailure('DERP CONSOLE '+text);
  return prior.apply(console,args)
}};
for(const method of ['pushState','replaceState']){const prior=history[method];history[method]=function(...args){
  globalThis.__derpHistoryStage=method+'-before';
  const result=prior.apply(this,args);
  globalThis.__derpHistoryStage=method+'-returned';
  if(location.search)document.title='DERP HISTORY '+globalThis.__derpHistoryStage+' '+location.search;
  return result
}};
window.addEventListener('DOMContentLoaded',()=>{const root=document.getElementById('root');if(!root)return;
  const report=()=>{document.title=globalThis.__derpFailure||'DERP DOM '+root.textContent.slice(0,180)};
  new MutationObserver(report).observe(root,{childList:true,subtree:true,characterData:true});report()
});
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
    pattern=rb'([A-Za-z_$][A-Za-z0-9_$]*)\(([A-Za-z_$][A-Za-z0-9_$]*)\);export\{'
    def observer(match):
        return b"const __derpFiber="+match[1]+b"("+match[2]+b");__derpFiber.addObserver(exit=>{derpFailure('DERP FIBER '+String(exit.cause||exit))});export{"
    data,count=re.subn(pattern,observer,data)
    if count!=1:raise SystemExit('expected one emitted application fiber; no unpinned replacement')
    module.write_bytes(data+b'\n;globalThis.__derpEvaluated=true;\n')
