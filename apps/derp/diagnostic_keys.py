#!/usr/bin/env python3
"""Trace the existing copied-app Window key boundary without a new listener."""
import argparse,hashlib,json,os,shutil,subprocess,sys
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('reference',type=Path);p.add_argument('output',type=Path);p.add_argument('--bun',type=Path,required=True);a=p.parse_args()
root=Path(__file__).resolve().parents[2];here=Path(__file__).resolve().parent
reference=a.reference.resolve();out=a.output.resolve();bun=a.bun.resolve()
if os.uname().machine!='aarch64':raise SystemExit('ARM runner required')
if not reference.is_relative_to(root/'artifacts') or not out.is_relative_to(root/'artifacts') or out.exists():raise ValueError('new ignored copied source required')
out.mkdir();copy=out/'reference';copy.mkdir()
subprocess.run(['rsync','-a','--exclude','target','--exclude','.git','--exclude','node_modules','--exclude','dist',str(reference)+'/',str(copy)+'/'],check=True)
shutil.copytree(reference/'node_modules',copy/'node_modules',symlinks=True)
records={}
def owned(relative):
 path=copy/relative
 if not path.resolve().is_relative_to(copy):raise ValueError('diagnostic write escapes copy')
 return path
def edit(relative,pin,old,new,prefix):
 path=owned(relative);before=path.read_text()
 if hashlib.sha256(before.encode()).hexdigest()!=pin or before.count(old)!=1:raise ValueError('pinned key diagnostic preimage differs')
 after=prefix+before.replace(old,new)
 for primitive in ('addEventListener(', 'setTimeout(', 'setInterval(', 'requestAnimationFrame(', 'queueMicrotask(', '.then('):
  if before.count(primitive)!=after.count(primitive):raise ValueError('diagnostic changed scheduling/listeners')
 path.write_text(after);records[relative]={'before':hashlib.sha256(before.encode()).hexdigest(),'after':hashlib.sha256(after.encode()).hexdigest()}
# Match the actual pure-paste baseline; no scheduler/focus/SSE adaptation is
# silently introduced while probing the Window boundary.
for relative,pin in {
 'src/desktop/aluminos-native-paste.ts':'7e63e67c7489d0df2053fb60d039f329c151cdceb86b2c6895179ff830624498',
 'src/features/explorer/file-tools-controller.ts':'01cf23f87e3a57fba1349e7d189e66080ae934834da5e3557b45f46af379b4af',
 'src/features/explorer/virtual-directory-binding.ts':'94c299bce25d76e31d5715e3f582eae8c24e2a016e49e6398a0d3bd17a284fb6',
 'src/lib/api/sse-shared-worker-client.ts':'48aae46dd22b9ad1f716e0bde2799255d5e54d602f5aff5bc1d9b1de062352c7',
 'node_modules/effect/dist/Scheduler.js':'cb25642aebaaf6b1f11c4ab5fceb10d0dc557dc5b2e2273594e2e0b44f0bb2ce',
 'node_modules/effectweb/dist/lazy.js':'704a566aba8c7b0b0b80add1ead26e4f5a48b92c9338c40f4f369848ce542218',
}.items():
 digest=hashlib.sha256((copy/relative).read_bytes()).hexdigest()
 if digest!=pin:raise ValueError('key diagnostic baseline differs: '+relative)
 records[relative]={'before':digest,'after':digest}
fixture=here/'tests/fixtures/key-diagnostic.ts';destination=owned('src/desktop/aluminos-key-diagnostic.ts')
if destination.exists() or destination.is_symlink():raise ValueError('unexpected existing key helper')
destination.write_bytes(fixture.read_bytes())
edit('src/desktop/aluminos-native-shortcuts.ts','de606df25f80705988a6c660297a8005415c316025e3130a025d5033e702d326',
 'const listener = (event: KeyboardEvent) => {','const listener = (event: KeyboardEvent) => {\n    recordKey(event)',"import {recordKey} from './aluminos-key-diagnostic'\n")
edit('src/desktop/DesktopPage.tsx','4f0a81352affab4148ca7a291dc60e8f54458b467fefa81acb26f43e25243b73',
 'stopClose = bridge?.onBeforeClose(() => Effect.runPromise(flushDesktopClose()))','stopClose = bridge?.onBeforeClose(() => keySnapshot())',"import {keySnapshot} from './aluminos-key-diagnostic'\n")
env=dict(os.environ,PATH=str(bun.parent)+':'+os.environ['PATH'])
subprocess.run([sys.executable,str(here/'tests/key_oracle_test.py')],check=True)
subprocess.run([str(bun),'test',str(here/'tests/key-diagnostic.test.ts')],cwd=here,env=dict(env,DERP_KEY_REFERENCE=str(copy)),check=True)
subprocess.run([str(bun),'run','build:client'],cwd=copy,env=env,check=True)
(out/'provenance.json').write_text(json.dumps({'source':str(reference),'builder_sha256':hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),'fixture_sha256':hashlib.sha256(fixture.read_bytes()).hexdigest(),'bun_sha256':hashlib.sha256(bun.read_bytes()).hexdigest(),'support':{str(name):hashlib.sha256((here/name).read_bytes()).hexdigest() for name in ('key_oracle.py','scheduler_oracle.py','tests/key_oracle_test.py','tests/key-diagnostic.test.ts')},'edits':records,'assets':{str(f.relative_to(copy/'dist/client')):hashlib.sha256(f.read_bytes()).hexdigest() for f in (copy/'dist/client').rglob('*') if f.is_file()},'policy':'DIAGNOSTIC ONLY; scalar writes inside existing Window listener; existing close-flush replaced by snapshot throw; no new listener/timer/focus repair'},indent=2)+'\n')
