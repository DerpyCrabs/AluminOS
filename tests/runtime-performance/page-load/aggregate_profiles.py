#!/usr/bin/env python3
"""Aggregate observed-navigation cycle periods; retain exact symbols per trial."""
import argparse,json,pathlib
p=argparse.ArgumentParser();p.add_argument('root',type=pathlib.Path)
p.add_argument('--page',choices=['all','speedometer','google'],default='all');a=p.parse_args();rows=[]
for page in (['speedometer','google'] if a.page=='all' else [a.page]):
 for cpus in [1,4]:
  sums={cpu:{'cpu':cpu,'samples':0,'period':0,'network_tls_samples':0,'network_tls_period':0} for cpu in range(cpus)}
  accepted=[f.parent for f in sorted(a.root.glob(f'native{cpus}-{page}-*/review.json')) if json.loads(f.read_text())['status']=='pass']
  assert len(accepted)==10
  for d in accepted:
   m=json.loads((d/'measurement.json').read_text());g=pathlib.Path(m['guest'])
   assert m['profile_frequency_hz']==99 and m['profile_window']=='qmp-enter-display-clock-monotonic-v1'
   profile=json.loads((g/'page-load-percpu.json').read_text());assert sorted(r['cpu'] for r in profile)==list(range(cpus))
   for r in profile:
    s=sums[r['cpu']];s['samples']+=r['totals'].get('samples',0);s['period']+=r['totals'].get('period',0)
    s['network_tls_samples']+=sum(x['samples'] for x in r['network_tls_symbols'])
    s['network_tls_period']+=sum(x['period'] for x in r['network_tls_symbols'])
   (d/'profile.json').write_text(json.dumps(profile,indent=2)+'\n')
  total=sum(s['period'] for s in sums.values());assert total>0
  network=sum(s['network_tls_period'] for s in sums.values())
  for s in sums.values():
   s['period_pct']=100*s['period']/total
   s['share_of_network_tls_period_pct']=100*s['network_tls_period']/network if network else None
  rows.append({'page':page,'configuration':f'native{cpus}','trials':10,'cpus':list(sums.values())})
(a.root/'cycle-attribution.json').write_text(json.dumps({'sampling_hz':99,'page_scope':a.page,'window':'actual QMP Enter send through selected changed displayed frame receipt, CLOCK_MONOTONIC; per-trial sampled uncertainty retained in measurement.json','limitations':'Leaf-PC cycle samples, not complete call stacks; small service sample counts limit precision. Other includes shared primitives not attributable by symbol alone.','rows':rows},indent=2)+'\n')
for r in rows:print(r['page'],r['configuration'],r['cpus'])
