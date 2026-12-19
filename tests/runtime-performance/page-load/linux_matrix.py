#!/usr/bin/env python3
"""Serial Linux4 block, fresh QEMU per trial; no concurrent native measurements."""
import argparse,json,pathlib,platform,subprocess,time
if platform.node() != 'spark-acb5':
 raise RuntimeError('Linux page-load matrix runs only on spark-3')
p=argparse.ArgumentParser();p.add_argument('--root',type=pathlib.Path,required=True);p.add_argument('--output',type=pathlib.Path,required=True);p.add_argument('--tls-fixture',type=pathlib.Path,required=True)
p.add_argument('--fixture-server', type=pathlib.Path, required=True)
p.add_argument('--page',choices=['all','speedometer','google'],default='all')
p.add_argument('--trials',type=int,choices=range(1,11),default=10)
a=p.parse_args()
r=a.root.resolve();out=a.output.resolve();out.mkdir(parents=True,exist_ok=True)
fixture=out/'linux-fixture';fixture.mkdir()
qmp=pathlib.Path('/home/crab/Projects/AluminOS-smp-evidence/qmp.py')
state=json.loads(subprocess.check_output(['python3',str(qmp),'query-status']))
assert state['status']=='paused',state
argv=['python3',str(a.fixture_server.resolve()),'/home/crab/Projects/AluminOS-runs/speedometer-2.0-67c14ad5-complete01/Speedometer2.0',str(a.tls_fixture.resolve()),str(fixture),'--blank-page']
with (fixture/'server.log').open('w') as log:
 server=subprocess.Popen(argv,stdout=log,stderr=subprocess.STDOUT)
 (fixture/'process.json').write_text(json.dumps({'pid':server.pid,'argv':argv},indent=2)+'\n')
 try:
  deadline=time.monotonic()+20
  while not (fixture/'ready.json').exists():
   assert server.poll() is None,'fixture exited before readiness'
   assert time.monotonic()<deadline,'fixture readiness timeout'
   time.sleep(.05)
  for page in (['speedometer','google'] if a.page=='all' else [a.page]):
   for trial in range(1,a.trials+1):
    boot=out/f'boot-linux4-{page}-{trial:02}'
    subprocess.run(['python3',str(r/'tests/runtime-performance/page-load/fresh_linux.py'),'--root',str(r),'--output',str(boot)],check=True)
    subprocess.run(['python3',str(qmp),'cont'],check=True)
    try:
     subprocess.run(['python3',str(r/'tests/runtime-performance/page-load/linux.py'),'--output',str(out),'--page',page,
       '--trials','1','--trial-start',str(trial),'--affinity',str(boot/'affinity/affinity.json')],check=True)
    finally:subprocess.run(['python3',str(qmp),'stop'],check=True)
 finally:
  try:subprocess.run(['python3',str(qmp),'stop'],check=True)
  finally:server.terminate();server.wait(timeout=10)
