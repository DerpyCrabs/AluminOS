#!/usr/bin/env python3
"""Summarize retained, harness-validated native results without recalculating scores."""
import argparse, hashlib, json, math
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('directory',type=Path);p.add_argument('--remote-guest',required=True)
p.add_argument('--cpus',type=int,choices=(1,4),required=True);p.add_argument('--diagnostic',action='store_true')
a=p.parse_args();d=a.directory
raw=(d/'speedometer-result.json').read_bytes();r=json.loads(raw);o=r['observations']
assert r['version']=='2.0' and r['readyState']=='complete'
assert o['iterationCount']==10 and o['suitesCount']==16 and o['stepCount']==o['finishedTestCount']==480
assert o['query']=='' and o['displayUnit']=='runs/min'
assert (o['viewportWidth'],o['viewportHeight'],o['devicePixelRatio'])==(960,668,1)
assert len(r['measuredValues'])==10
assert math.isfinite(float(r['resultNumber'])) and float(r['resultNumber'])>0
serial=(d/'serial.log').read_text()
trace=[l.split('DEADLINE-TRACE ',1)[1] for l in serial.splitlines() if 'DEADLINE-TRACE diagnostic=' in l]
assert len(trace)==int(a.diagnostic)
record=dict(remote_guest=a.remote_guest,cpus=a.cpus,diagnostic_only=a.diagnostic,
 official_score_eligible=not a.diagnostic,score=r['resultNumber'],unit='runs/min',observations=o,
 iteration_scores=[v['score'] for v in r['measuredValues']],result_sha256=hashlib.sha256(raw).hexdigest(),
 serial_sha256=hashlib.sha256((d/'serial.log').read_bytes()).hexdigest(),
 harness_result=(d/'result.txt').read_text(),
 limits=['single run; no statistical significance claim','diagnostic harness classification remains unverified by design; final screenshot review recorded separately'])
if trace:
 fields=dict(x.split('=',1) for x in trace[0].split())
 assert fields['valid']=='true' and fields['phases']=='480' and fields['active']=='false'
 assert int(fields['scored-late-ns'])+int(fields['unscored-late-ns'])==int(fields['late-total-ns'])
 record['trace']={k:(v if v in ('true','false') else int(v)) for k,v in fields.items()}
 record['trace_window']='native timer dispatch from initialization through completed-result observation; unscored includes setup and inter-step periods'
(d/'evidence.json').write_text(json.dumps(record,indent=2)+'\n')
print(f'{d}: {r["resultNumber"]} runs/min; diagnostic={a.diagnostic}; 480 steps')
