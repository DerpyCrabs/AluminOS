#!/usr/bin/env python3
"""Post-run provenance for the single native4 regression control."""
import argparse,hashlib,json,pathlib,subprocess
p=argparse.ArgumentParser();p.add_argument('control',type=pathlib.Path);p.add_argument('pages',type=pathlib.Path);a=p.parse_args()
g=pathlib.Path((a.control/'guest.txt').read_text().strip());result=json.loads((g/'speedometer-result.json').read_text());obs=result['observations']
assert [obs['iterationCount'],obs['stepCount'],obs['finishedTestCount'],obs['suitesCount'],obs['viewportWidth'],obs['viewportHeight'],obs['devicePixelRatio']]==[10,480,480,16,960,668,1]
assert float(result['resultsWithStatistics'])>0
manifest=g.parent/'browser-inputs/inputs-manifest.json';raw=manifest.read_bytes()
assert hashlib.sha256(raw).hexdigest()=='054389e0c61530e42d6c33a9552ec13b265257b77b5ba956df235b0e5af99684'
entries=json.loads(raw);assert len(entries)==78
for entry in entries:
 data=(manifest.parent/entry['name']).read_bytes();assert len(data)==entry['bytes'] and hashlib.sha256(data).hexdigest()==entry['sha256']
first=json.loads((a.pages/'native4-speedometer-01/measurement.json').read_text());before=json.loads((pathlib.Path(first['guest'])/'source-manifest.json').read_text())['files'];after=json.loads((g/'source-manifest.json').read_text())['files']
def production(k):return k.endswith(('.rs','Cargo.toml','Cargo.lock','.ld')) and not k.startswith(('xtask/','tests/')) and '/tests/' not in k
assert {k:v for k,v in before.items() if production(k)}=={k:v for k,v in after.items() if production(k)}
affinity=json.loads((g/'affinity.json').read_text());assert affinity['requested']['cpus']==[5,6,7,8] and affinity['requested']['io']==9
assert affinity['exe_sha256']=='0b9c361c274b92b8ae3f4183900e7c9cc3a73150415be057bfad57abd1f7e446'
(a.control/'profile-input.json').write_text(json.dumps({'guest':str(g)})+'\n')
subprocess.run(['python3',str(pathlib.Path(__file__).with_name('profile.py')),str(a.control/'profile-input.json')],check=True)
profile=json.loads((g/'page-load-percpu.json').read_text());(a.control/'percpu-profile.json').write_text(json.dumps(profile,indent=2)+'\n')
files=['serial.log','qmp.jsonl','result.txt','command.txt','source-manifest.json','speedometer-result.json','affinity.json','perf-command.json','perf-finish.json']
hashes={f:hashlib.sha256((g/f).read_bytes()).hexdigest() for f in files};hashes['perf-benchmark.data']=subprocess.check_output(['sudo','-n','sha256sum',str(g/'perf-benchmark.data')],text=True).split()[0]
evidence={'status':'pass','runner':'spark-3','guest':str(g),'score':result['resultsWithStatistics'],'unit':'runs/min','observations':obs,'iteration_scores':[x['score'] for x in result['measuredValues']],'frozen_inputs_rehashed':78,'frozen_manifest_sha256':hashlib.sha256(raw).hexdigest(),'production_rust_build_source_matches_page_matrix':True,'source_delta':{k:{'page':before.get(k),'control':after.get(k)} for k in sorted(before.keys()|after.keys()) if before.get(k)!=after.get(k)},'affinity':affinity,'hashes':hashes,'profile_scope':'Whole captured guest run including startup; diagnostic leaf-PC cycle periods.','harness_result':(g/'result.txt').read_text(),'limits':['One regression control, not evidence of statistical significance or multicore Speedometer gain.','Diagnostic harness reports unverified by design; actual official JSON, lifecycle, input provenance and final capture supply acceptance.']}
(a.control/'evidence.json').write_text(json.dumps(evidence,indent=2)+'\n');print('PASS: official480-step control,78 frozen inputs, unchanged production sources and per-CPU profile')
