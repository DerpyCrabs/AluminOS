#!/usr/bin/env python3
"""Build finite write-only scheduler tracing in a NEW ignored copied frontend.

Does not install timers, observers or microtask drains; not a production fix.
"""
import argparse,hashlib,json,os,shutil,subprocess,sys
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('reference',type=Path);p.add_argument('output',type=Path);p.add_argument('--bun',type=Path,required=True);p.add_argument('--preserve-timer-callbacks',action='store_true');p.add_argument('--lazy-only',action='store_true');a=p.parse_args()
root=Path(__file__).resolve().parents[2];here=Path(__file__).resolve().parent
reference=a.reference.resolve();output=a.output.resolve();bun=a.bun.resolve()
builder_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
if os.uname().machine!='aarch64':raise SystemExit('ARM runner required')
if not reference.is_relative_to(root/'artifacts') or not output.is_relative_to(root/'artifacts') or output.exists():raise SystemExit('new ignored dedicated source copy required')
output.mkdir();copy=output/'reference';copy.mkdir()
subprocess.run(['rsync','-a','--exclude','target','--exclude','.git','--exclude','node_modules','--exclude','dist',str(reference)+'/',str(copy)+'/'],check=True)
shutil.copytree(reference/'node_modules',copy/'node_modules',symlinks=True)
# Every write below is checked to resolve INSIDE this new copy, never a cached
# symlink target or the original reference tree.
records={}
def owned(relative):
    path=copy/relative
    if not path.resolve().is_relative_to(copy):raise ValueError('diagnostic write escapes copy')
    return path
def edit(relative,expected,transform):
    path=owned(relative)
    if not path.is_file():raise ValueError('nonregular diagnostic source')
    before=path.read_text();digest=hashlib.sha256(before.encode()).hexdigest()
    if digest!=expected:raise ValueError(f'pinned diagnostic preimage differs: {relative} {digest}')
    after=transform(before)
    # Instrumentation cannot add scheduling operations or a second observer.
    primitives=('setTimeout(', 'setInterval(', 'queueMicrotask(', '.then(', '.addObserver(', '.runFork(')
    scheduling={name:before.count(name) for name in primitives}
    if any(after.count(name)!=count for name,count in scheduling.items()):raise ValueError(f'diagnostic changed scheduling primitives: {relative}')
    path.write_text(after)
    records[relative]={'before':digest,'after':hashlib.sha256(after.encode()).hexdigest(),'scheduling_primitive_counts':scheduling}
def replace(text,old,new):
    if text.count(old)!=1:raise ValueError(f'exact diagnostic marker count differs: {old}')
    return text.replace(old,new)
mark='''const trace = globalThis.__derpEffectTrace ??= { next:1, rows:[], overflow:false, timerCallbacksObserved:TIMER_CALLBACKS_OBSERVED };
const mark = (kind,id=0,extra=0) => { if(trace.rows.length<4096)trace.rows.push([kind,id,extra]);else trace.overflow=true; };
'''.replace('TIMER_CALLBACKS_OBSERVED','false' if a.preserve_timer_callbacks or a.lazy_only else 'true')
def scheduler(s):
    s=replace(s,'import * as Context from "./Context.js";','import * as Context from "./Context.js";\n'+mark)
    if not a.preserve_timer_callbacks:
        s=replace(s,'const setMicrotask = f => {','const setMicrotask = f => {\n  const id=trace.next++;mark("micro-admit",id);')
        s=replace(s,'    if (!cancelled) f();','    if (!cancelled) {mark("micro-fire",id);f();}')
        s=replace(s,'    cancelled = true;','    mark("micro-cancel",id);cancelled = true;')
        s=replace(s,'  const timer = globalThis.setImmediate(f);','  const id=trace.next++;mark("immediate-admit",id);\n  const timer = globalThis.setImmediate(() => {mark("immediate-fire",id);f();});')
        s=replace(s,'  return () => globalThis.clearImmediate(timer);','  return () => {mark("immediate-cancel",id);globalThis.clearImmediate(timer);};')
        s=replace(s,'    return setMicrotask(f);','    mark("timer-fallback");return setMicrotask(f);')
        s=replace(s,'  const timer = setTimeout(f, 0);','  const id=trace.next++;mark("timeout-admit",id);\n  const timer = setTimeout(() => {mark("timeout-fire",id);f();}, 0);')
        s=replace(s,'  return () => clearTimeout(timer);','  return () => {mark("timeout-cancel",id);clearTimeout(timer);};')
    s=replace(s,'class MixedSchedulerDispatcher {','class MixedSchedulerDispatcher {\n  diagId=trace.next++;')
    s=replace(s,'    this.tasks.scheduleTask(task, priority);','    mark("dispatch-enqueue",this.diagId,this.running===undefined?0:1);\n    this.tasks.scheduleTask(task, priority);')
    s=replace(s,'      this.running = this.setImmediate(this.afterScheduled);','      mark("dispatch-arm",this.diagId);\n      this.running = this.setImmediate(this.afterScheduled);\n      mark("dispatch-armed",this.diagId,typeof this.running==="function"?1:0);')
    s=replace(s,'  afterScheduled = () => {','  afterScheduled = () => {\n    mark("dispatch-fire",this.diagId);')
    s=replace(s,'    const buckets = this.tasks.drain();','    const buckets = this.tasks.drain();\n    mark("dispatch-drain",this.diagId,buckets.reduce((n,b)=>n+b[1].length,0));')
    s=replace(s,'        toRun[j]();','        mark("fiber-resume",this.diagId);\n        toRun[j]();\n        mark("fiber-return",this.diagId);')
    s=replace(s,'        this.running();','        mark("dispatch-flush",this.diagId);\n        this.running();')
    return s
def lazy(s):
    s=mark+s
    s=replace(s,'      fiber = runtime.runFork(Effect.suspend(load));','      mark("lazy-load");\n      fiber = runtime.runFork(Effect.suspend(load));')
    s=replace(s,'    fiber.addObserver((exit) => {','    fiber.addObserver((exit) => {\n      mark("lazy-exit",0,exit._tag==="Success"?1:0);')
    s=replace(s,'          loaded = exit.value;','          mark("lazy-render");\n          loaded = exit.value;')
    return s
def text(s):
    helper='const diag=(phase:string)=>{const t=(globalThis as any).__derpEffectTrace;if(t){if(t.rows.length<4096)t.rows.push([phase,0,0]);else t.overflow=true}}\n'
    s=helper+s
    s=replace(s,"Effect.tryPromise(() => import('./PlainTextDocument'))","Effect.tryPromise(() => {diag('text-import');return import('./PlainTextDocument')})")
    s=replace(s,'(module) => module.default','(module) => {diag("text-map");return module.default}')
    return s
edit('node_modules/effect/dist/Scheduler.js','cb25642aebaaf6b1f11c4ab5fceb10d0dc557dc5b2e2273594e2e0b44f0bb2ce',lambda s:s if a.lazy_only else scheduler(s))
edit('node_modules/effectweb/dist/lazy.js','704a566aba8c7b0b0b80add1ead26e4f5a48b92c9338c40f4f369848ce542218',lazy)
edit('src/lib/editor/LazyPlainTextDocument.tsx','47fb9c2b1233bc496d771c932e1fcf760bf86c56809275606b37df8412abc9dc',text)
# Preserve the real module promise: no additional .then or root fiber observer.
edit('src/lib/editor/PlainTextDocument.tsx','80e34b6e39b72f09649b0780f81dd57f9be5639ed16ee33899c9bccb067fbdad',
     lambda s:'const trace=(globalThis as any).__derpEffectTrace;if(trace){if(trace.rows.length<4096)trace.rows.push(["text-module-eval",0,0]);else trace.overflow=true;}\n'+s)
script=(here/'tests/fixtures/scheduler-snapshot.js').read_bytes()
helper=owned('src/desktop/aluminos-scheduler-snapshot.ts')
if helper.exists() or helper.is_symlink():raise ValueError('unexpected existing diagnostic helper')
helper.write_bytes(b'// @ts-nocheck\n'+script+b'\nexport {schedulerSnapshot}\n')
def controller(s):
    s="import {schedulerSnapshot} from './aluminos-scheduler-snapshot'\n"+s
    return replace(s,'stopClose = bridge?.onBeforeClose(() => Effect.runPromise(flushDesktopClose()))','stopClose = bridge?.onBeforeClose(() => schedulerSnapshot())')
edit('src/desktop/DesktopPage.tsx','4f0a81352affab4148ca7a291dc60e8f54458b467fefa81acb26f43e25243b73',controller)
env=dict(os.environ,PATH=str(bun.parent)+':'+os.environ['PATH'])
subprocess.run([sys.executable,str(here/'tests/scheduler_oracle_test.py')],check=True)
subprocess.run([str(bun),'test',str(here/'tests/scheduler-snapshot.test.ts')],cwd=here,check=True)
if a.preserve_timer_callbacks and not a.lazy_only:
    subprocess.run([str(bun),'test',str(here/'tests/scheduler-callbacks.test.ts')],cwd=here,env=dict(env,DERP_SCHEDULER_COPY=str(copy)),check=True)
subprocess.run([str(bun),'run','build:client'],cwd=copy,env=env,check=True)

assets={str(path.relative_to(copy/'dist/client')):hashlib.sha256(path.read_bytes()).hexdigest() for path in (copy/'dist/client').rglob('*') if path.is_file()}
compiled=b''.join(path.read_bytes() for path in (copy/'dist/client/assets').glob('*.js'))
for name in ((b'timeout-admit',b'timeout-fire') if not a.preserve_timer_callbacks and not a.lazy_only else ())+((b'dispatch-armed',) if not a.lazy_only else ())+(b'lazy-exit',b'text-import',b'text-map',b'text-module-eval',b'DERP-SCHED-SNAPSHOT'):
    if name not in compiled:raise ValueError(f'diagnostic code omitted from bundle: {name}')
(output/'provenance.json').write_text(json.dumps({'source':str(reference),'timer_callback_mode':'scheduler-untouched' if a.lazy_only else ('original-unobserved' if a.preserve_timer_callbacks else 'wrapped-observed'),'builder_sha256':builder_sha256,'edits':records,'fixture_sha256':hashlib.sha256(script).hexdigest(),'diagnostic_support':{name:hashlib.sha256((here/name).read_bytes()).hexdigest() for name in ('scheduler_oracle.py','tests/scheduler_oracle_test.py','tests/scheduler-snapshot.test.ts','tests/scheduler-callbacks.test.ts')},'bun_sha256':hashlib.sha256(bun.read_bytes()).hexdigest(),'assets':assets,'policy':'finite scalar writes only; no timer/observer/checkpoint added; actual existing observer marked; normal frontend acceptance forbidden'},indent=2)+'\n')
