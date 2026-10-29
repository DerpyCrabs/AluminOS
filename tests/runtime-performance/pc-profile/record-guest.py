#!/usr/bin/env python3
"""Bounded diagnostic perf capture of an explicitly identified project QEMU."""
import argparse,hashlib,json,os,pathlib,platform,signal,subprocess,time
p=argparse.ArgumentParser(description=__doc__);p.add_argument('guest',type=pathlib.Path);p.add_argument('pid',type=int);p.add_argument('--seconds',type=int,default=480);p.add_argument('--frequency',type=int,default=99);a=p.parse_args();assert 1<=a.seconds<=1200
if not 1 <= a.frequency <= 9999: p.error('frequency must be between 1 and 9999 Hz')
if platform.node() != 'spark-acb5': p.error('Guest performance capture runs only on spark-3')
g=a.guest.resolve();assert 'AluminOS-runs' in g.parts and g.name.startswith('aarch64-browser-')
proc=pathlib.Path('/proc')/str(a.pid);cmd=(proc/'cmdline').read_bytes();assert cmd.split(b'\0')[0].decode()==str(g/'qemu-system-aarch64')
placement=g/'affinity.json'
if placement.exists():
 affinity=json.loads(placement.read_text())
 assert affinity['status']=='applied' and affinity['pid']==a.pid
 assert affinity['starttime']==(proc/'stat').read_text().split(') ',1)[1].split()[19]
 assert affinity['command_sha256']==hashlib.sha256(cmd).hexdigest()
 tids=sorted(row['thread-id'] for row in affinity['requested']['qmp']['return'])
 actual={t.name:sorted(os.sched_getaffinity(int(t.name))) for t in (proc/'task').iterdir()}
 assert all(str(t) in actual for t in tids)
 assert all(mask==affinity['after'].get(t,[affinity['requested']['io']]) for t,mask in actual.items())
else:
 assert all(os.sched_getaffinity(int(t.name))=={5} for t in (proc/'task').iterdir())
 tids=sorted(int(t.name) for t in (proc/'task').iterdir())
output=g/'perf-benchmark.data';assert not output.exists()
argv=['sudo','-n','perf','kvm','--guest','record','--clockid','monotonic','-e','cycles:G','-F',str(a.frequency),'--sample-cpu','-t',','.join(map(str,tids)),'-o',str(output),'--','sleep',str(a.seconds)]
record={'argv':argv,'qemu_pid':a.pid,'qemu_starttime':(proc/'stat').read_text().split(') ',1)[1].split()[19],'qemu_cmdline_sha256':hashlib.sha256(cmd).hexdigest(),'tids':tids,'start_monotonic_ns':time.monotonic_ns(),'note':'Diagnostic capture; idle symbol attribution is not a scored-work boundary. No result is a production performance claim.'}
record['sample_clock'] = 'CLOCK_MONOTONIC'
record['requested_frequency_hz'] = a.frequency
(g/'perf-command.json').write_text(json.dumps(record,indent=2)+'\n')
with (g/'perf-record.log').open('wb') as log:
 child=subprocess.Popen(argv,stdin=subprocess.DEVNULL,stdout=log,stderr=log,start_new_session=True)
 (g/'perf-process.json').write_text(json.dumps({'pid':child.pid,'pgid':os.getpgid(child.pid),'started_ns':time.monotonic_ns()},indent=2)+'\n')
 print('perf process',child.pid,flush=True)
 reason='perf_exit'
 while child.poll() is None:
  if (g/'speedometer-result.json').exists() or (g/'result.txt').exists():
   reason='result' if (g/'speedometer-result.json').exists() else 'guest_terminal'
   os.killpg(child.pid,signal.SIGINT);break
  time.sleep(.5)
 try:code=child.wait(timeout=30)
 except subprocess.TimeoutExpired:
  (g/'perf-finish.json').write_text(json.dumps({'reason':'observation_timeout','pid':child.pid,'still_live':True})+'\n');raise
 (g/'perf-finish.json').write_text(json.dumps({'reason':reason,'returncode':code,'finish_monotonic_ns':time.monotonic_ns()},indent=2)+'\n')
 print('perf finished',reason,code,flush=True)
