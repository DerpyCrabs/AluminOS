#!/usr/bin/env python3
"""Serial matched native trials, alternating CPU-count order within each pair."""
import argparse,json,pathlib,platform
from native import collect, CANDIDATE
if platform.node() != 'spark-acb5':
 raise RuntimeError('Native page-load matrix runs only on spark-3')
p=argparse.ArgumentParser();p.add_argument('--root',type=pathlib.Path,required=True);p.add_argument('--output',type=pathlib.Path,required=True);p.add_argument('--candidate',default=CANDIDATE)
p.add_argument('--page',choices=['all','speedometer','google'],default='all')
a=p.parse_args()
a.output.mkdir(parents=True,exist_ok=True)
order=[(page,cpus,trial) for page in (['speedometer','google'] if a.page=='all' else [a.page]) for trial in range(1,11) for cpus in ([1,4] if trial%2 else [4,1])]
(a.output/'native-order.json').write_text(json.dumps(order,indent=2)+'\n')
for page,cpus,trial in order:
    print(f'START native{cpus} {page} trial={trial}',flush=True)
    collect(a.root.resolve(),a.output.resolve(),page,cpus,trial,candidate=a.candidate)
