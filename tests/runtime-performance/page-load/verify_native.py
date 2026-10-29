#!/usr/bin/env python3
"""Rehash frozen inputs and authenticate each final native trial after collection."""
import argparse,hashlib,json,pathlib,subprocess
p=argparse.ArgumentParser();p.add_argument('root',type=pathlib.Path)
p.add_argument('--page',choices=['all','speedometer','google'],default='all');a=p.parse_args()
def digest(path):
 try:return hashlib.sha256(path.read_bytes()).hexdigest()
 except PermissionError:
  assert path.name=='perf-benchmark.data'
  return subprocess.check_output(['sudo','-n','sha256sum',str(path)],text=True).split()[0]
reference=None;source=None;records=[]
expected_manifest='054389e0c61530e42d6c33a9552ec13b265257b77b5ba956df235b0e5af99684'
for page in (['speedometer','google'] if a.page=='all' else [a.page]):
 for cpus in [1,4]:
  attempts=sorted(a.root.glob(f'native{cpus}-{page}-*/measurement.json'));assert len(attempts)==10
  assert sorted(json.loads(f.read_text())['trial'] for f in attempts)==list(range(1,11))
  for file in attempts:
   d=file.parent;m=json.loads(file.read_text());trial=m['trial'];g=pathlib.Path(m['guest'])
   assert not m.get('diagnostic_no_profile',False), 'observer-cost diagnostic is not an acceptance trial'
   assert not m.get('diagnostic_host_recording',False), 'host trace is not an acceptance trial'
   assert not m.get('diagnostic_preallocated_ram',False), 'different RAM backing is not an ordinary acceptance trial'
   assert m['profile_frequency_hz']==99, 'acceptance uses the fixed 99 Hz native profile setting'
   assert m['profile_clock']=='CLOCK_MONOTONIC' and m['profile_window']=='qmp-enter-display-clock-monotonic-v1'
   samples=[json.loads(line) for line in (g/'page-load-samples.jsonl').read_text().splitlines()]
   assert samples and all(s.get('observer')=='qmp-readable-v1' for s in samples)
   result=(g/'result.txt').read_text();serial=(g/'serial.log').read_text()
   assert 'exit=Some(0)' in result and 'timeout=false' in result and 'quit_acknowledged: true' in result,result
   assert not any(x in serial for x in ['TEST FAIL','browser-fatal','BROWSER fatal','surface operation=']),g
   assert 'surface-trace' not in serial,'diagnostic trace left enabled'
   assert 'task-trace' not in serial,'owner task diagnostic trace left enabled'
   assert 'present-trace' not in serial,'presentation diagnostic trace left enabled'
   assert 'page-load-navigation ns=' in serial and 'url navigate=' in serial and ' accepted' in serial
   inputs=g.parent/'browser-inputs';raw=(inputs/'inputs-manifest.json').read_bytes()
   assert hashlib.sha256(raw).hexdigest()==expected_manifest,'frozen input manifest changed'
   manifest=json.loads(raw);assert len(manifest)==78
   for entry in manifest:
    data=(inputs/entry['name']).read_bytes()
    assert len(data)==entry['bytes'] and hashlib.sha256(data).hexdigest()==entry['sha256'],entry['name']
   files=json.loads((g/'source-manifest.json').read_text())['files']
   compiled={k:v for k,v in files.items() if k.endswith(('.rs','Cargo.toml','Cargo.lock','.ld'))}
   if source is None:source=compiled
   assert compiled==source,'compiled source changed within matrix'
   affinity=json.loads((g/'affinity.json').read_text());qmp=affinity['requested']['qmp']['return']
   assert affinity['status']=='applied' and len(qmp)==cpus
   homes=[5] if cpus==1 else [5,6,7,8]
   assert affinity['requested']['cpus']==homes and affinity['requested']['io']==9
   assert affinity['exe_sha256']=='0b9c361c274b92b8ae3f4183900e7c9cc3a73150415be057bfad57abd1f7e446'
   assert all(affinity['after'][str(c['thread-id'])]==[homes[c['cpu-index']]] for c in qmp)
   command=(g/'command.txt').read_text()
   for key,value in [('-machine','virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off'),('-accel','kvm'),('-cpu','host'),('-m','8192M'),('-smp',str(cpus))]:
    assert f'"{key}" "{value}"' in command,(g,key,value)
   perf=json.loads((g/'perf-command.json').read_text())
   assert perf['qemu_pid']==affinity['pid'] and perf['qemu_starttime']==affinity['starttime']
   assert perf['qemu_cmdline_sha256']==affinity['command_sha256']
   assert sorted(perf['tids'])==sorted(c['thread-id'] for c in qmp)
   assert (g/'perf-benchmark.data').stat().st_size>0
   paths=['serial.log','result.txt','source-manifest.json','affinity.json','perf-command.json','perf-benchmark.data','page-load-samples.jsonl']
   records.append({'configuration':f'native{cpus}','page':page,'trial':trial,'guest':str(g),
    'hashes':{name:digest(g/name) for name in paths},'frozen_inputs_rehashed':78})
(a.root/'native-verification.json').write_text(json.dumps({'status':'pass','page_scope':a.page,'frozen_manifest_sha256':expected_manifest,'compiled_sources':source,'records':records},indent=2)+'\n')
print(f'PASS: {len(records)} native attempts; unchanged Rust/build source; 78 frozen inputs rehashed per attempt; QMP shutdown and perf identities checked. Visual acceptance is separate.')
