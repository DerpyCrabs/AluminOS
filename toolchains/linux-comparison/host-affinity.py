#!/usr/bin/env python3
"""Reversible host-only QEMU affinity control; never an OS performance change."""
import argparse, hashlib, json, os, pathlib, platform, time
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--pid',type=int,required=True)
p.add_argument('--exe',type=pathlib.Path,required=True)
p.add_argument('--cpu',type=int)
p.add_argument('--restore',type=pathlib.Path)
p.add_argument('--record',type=pathlib.Path,required=True)
a=p.parse_args()
assert (a.cpu is None)!=(a.restore is None), 'select cpu or restore'
assert not a.record.exists(), 'never overwrite a prior attempt'
proc=pathlib.Path('/proc')/str(a.pid)
cmd=(proc/'cmdline').read_bytes()
assert cmd.split(b'\0')[0].decode()==str(a.exe), 'unexpected QEMU executable'
assert a.exe.name=='qemu-system-aarch64'
identity=(proc/'stat').read_text().split(') ',1)[1].split()[19]
before={int(t.name):sorted(os.sched_getaffinity(int(t.name))) for t in (proc/'task').iterdir()}
record=dict(pid=a.pid,starttime=identity,exe=str(a.exe),cmdline_sha256=hashlib.sha256(cmd).hexdigest(),before=before,host=platform.uname()._asdict(),time_ns=time.time_ns(),requested_cpu=a.cpu)
if a.restore:
 old=json.loads(a.restore.read_text())
 assert old['pid']==a.pid and old['starttime']==identity and old['cmdline_sha256']==record['cmdline_sha256']
 target={t:old['before'].get(str(t),old['before'][str(a.pid)]) for t in before}
else:
 assert a.cpu>=0
 target={t:[a.cpu] for t in before}
 cpu=pathlib.Path('/sys/devices/system/cpu')/f'cpu{a.cpu}'
 record['cpu_topology']={str(f.relative_to(cpu)):f.read_text().strip() for f in [cpu/'topology/core_id',cpu/'topology/physical_package_id',cpu/'cpufreq/cpuinfo_max_freq',cpu/'cpufreq/scaling_governor'] if f.is_file()}
a.record.parent.mkdir(parents=True,exist_ok=True)
record['status']='pending';a.record.write_text(json.dumps(record,indent=2)+'\n')
try:
 # Main thread first: future children inherit its selected affinity.
 for tid in [a.pid]+sorted(t for t in before if t!=a.pid):os.sched_setaffinity(tid,target[tid])
 after={int(t.name):sorted(os.sched_getaffinity(int(t.name))) for t in (proc/'task').iterdir()}
 assert all(cpus==target.get(t,target[a.pid]) for t,cpus in after.items()), 'thread affinity changed concurrently'
 record.update(after=after,status='applied')
except Exception as e:
 record.update(status='failed',error=repr(e))
 # Restore every surviving original thread on failure.
 for tid,cpus in before.items():
  try:os.sched_setaffinity(tid,cpus)
  except ProcessLookupError:pass
 raise
finally:a.record.write_text(json.dumps(record,indent=2)+'\n')
print(a.record)
