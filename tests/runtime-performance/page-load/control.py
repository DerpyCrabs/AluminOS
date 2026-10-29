#!/usr/bin/env python3
"""One final native4 official Speedometer regression control via physical input."""
import argparse,hashlib,json,os,pathlib,platform,subprocess,time
from PIL import Image
from native import CANDIDATE
if platform.node() != 'spark-acb5':
 raise RuntimeError('Native Speedometer control runs only on spark-3')
p=argparse.ArgumentParser();p.add_argument('--root',type=pathlib.Path,required=True);p.add_argument('--output',type=pathlib.Path,required=True);p.add_argument('--reference',type=pathlib.Path,required=True);p.add_argument('--candidate',default=CANDIDATE);a=p.parse_args()
r=a.root.resolve();out=a.output.resolve();out.mkdir()
reference=hashlib.sha256(Image.open(a.reference).convert('RGB').crop((32,68,992,736)).tobytes()).hexdigest()
env=dict(os.environ,ALUMINOS_ARM_BROWSER_CANDIDATE=a.candidate,ALUMINOS_QEMU_PINNING='5,6,7,8:9',CARGO_BUILD_JOBS='4');env.pop('ALUMINOS_PAGE_LOAD',None)
before=set((r/'target/xtask/logs').glob('run-*'));g=None;started=False;profile=None
with (out/'harness.log').open('w') as log:
 child=subprocess.Popen(['cargo','+nightly-2026-10-26','xtask','run','--target','aarch64','--case','browser-speedometer-smp','--timeout','1800'],cwd=r,env=env,stdout=log,stderr=subprocess.STDOUT)
 deadline=time.monotonic()+1950
 try:
  while child.poll() is None and time.monotonic()<deadline:
   if g is None:
    candidates=[g for inv in set((r/'target/xtask/logs').glob('run-*'))-before for g in inv.glob('aarch64-browser-speedometer-smp-*') if g.is_dir()]
    assert len(candidates)<=1
    if candidates:g=candidates[0];(out/'guest.txt').write_text(str(g)+'\n')
   if g is not None:
    if profile is None and (g/'affinity.json').exists():
     identity=json.loads((g/'affinity.json').read_text())
     with (out/'profile.log').open('w') as f:profile=subprocess.Popen(['python3',str(r/'tests/runtime-performance/pc-profile/record-guest.py'),str(g),str(identity['pid']),'--seconds','1200'],stdout=f,stderr=subprocess.STDOUT)
    if not started:
     captures=sorted(g.glob('browser-google-*.ppm'))
     for capture in captures[-2:]:
      try:
       with Image.open(capture) as image:
        digest=hashlib.sha256(image.convert('RGB').crop((32,68,992,736)).tobytes()).hexdigest()
        if digest!=reference:continue
        image.save(out/'cold-index.png')
      except (OSError,ValueError):continue
      actions=[[{'type':'abs','data':{'axis':'x','value':round(512*32767/1023)}},{'type':'abs','data':{'axis':'y','value':round(538*32767/767)}},{'type':'btn','data':{'down':True,'button':'left'}}],[{'type':'btn','data':{'down':False,'button':'left'}}]]
      with (g/'google-input.jsonl').open('a') as f:
       for events in actions:f.write(json.dumps(events)+'\n')
      (out/'start.json').write_text(json.dumps({'host_ns':time.monotonic_ns(),'capture':str(capture),'content_sha256':digest,'actions':actions},indent=2)+'\n');started=True;break
   time.sleep(.2)
  assert child.poll() is not None,'regression control deadline exceeded'
  assert started and g is not None and (g/'speedometer-result.json').exists(),'missing actual completed Speedometer result'
  serial=(g/'serial.log').read_text();harness=(g/'result.txt').read_text()
  assert not any(x in serial for x in ['TEST FAIL','browser-fatal','BROWSER fatal']), 'fatal regression control'
  assert 'exit=Some(0)' in harness and 'timeout=false' in harness and 'quit_acknowledged: true' in harness,harness
  result=json.loads((g/'speedometer-result.json').read_text());obs=result['observations']
  assert [obs['iterationCount'],obs['stepCount'],obs['finishedTestCount'],obs['suitesCount']]==[10,480,480,16],obs
  assert [obs['viewportWidth'],obs['viewportHeight'],obs['devicePixelRatio']]==[960,668,1],obs
  (out/'speedometer-result.json').write_text(json.dumps(result,indent=2)+'\n');Image.open(g/'display.ppm').save(out/'final.png')
  if profile is not None:profile.wait(timeout=35)
  print(json.dumps({'guest':str(g),'score':result['resultsWithStatistics'],'observations':obs}),flush=True)
 finally:
  if child.poll() is None:child.terminate();child.wait(timeout=15)
