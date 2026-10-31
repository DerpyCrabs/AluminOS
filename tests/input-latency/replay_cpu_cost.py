#!/usr/bin/env python3
"""Offline replay of the fixed, observed D/activity/D 400-event CPU matrix."""
import argparse
import hashlib
import json
import sys
from pathlib import Path
import cpu_cost


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('matrix',type=Path)
    parser.add_argument('output',type=Path,help='new ignored/external evidence directory')
    args=parser.parse_args()
    matrix=args.matrix.resolve();args.output.mkdir(parents=True,exist_ok=False)
    plan=json.loads((matrix/'precollection-plan.json').read_text())
    if digest(Path(cpu_cost.__file__))!=plan['helper_sha256']['cpu_cost.py']:
        raise ValueError('reducer differs from the predeclared executed source')
    rows=json.loads((matrix/'runs.json').read_text())
    if [(r['label'],r['policy']) for r in rows]!=[('deadline1','deadline'),('deadline-activity1','deadline-activity'),('deadline2','deadline')]:
        raise ValueError('three distinct fixed ordered arms required')
    if len({r['run'] for r in rows})!=3 or len({r['source_manifest_sha256'] for r in rows})!=1:
        raise ValueError('duplicate runs or different sources')
    sys.path.insert(0,str(cpu_cost.ROOT/'tests/input-latency'))
    from compare_runs import validate
    reports=[]
    for row in rows:
        label=row['label'];run=Path(row['run'])
        if row['collection_exit']!=0 or row['replay_exit']!=0:
            raise ValueError('collection/replay failure retained; no cost qualification')
        paths={'samples':matrix/(label+'-proc.jsonl'),'replay':matrix/(label+'-replay.json'),
               'observation':run/'cpu-observation.json','qmp':run/'qmp.jsonl',
               'owned_process':matrix/(label+'-owned-process.json')}
        replay=json.loads(paths['replay'].read_text());validate(replay)
        if replay['samples']!=json.loads((run/'input-latency-results.json').read_text())['samples']:
            raise ValueError('collector endpoints differ from independent pixel/trace replay')
        owned=json.loads(paths['owned_process'].read_text())
        observation=json.loads(paths['observation'].read_text())
        if owned['observation']!=observation:raise ValueError('owned identity changed')
        samples=[json.loads(line) for line in paths['samples'].read_text().splitlines()]
        packets=[json.loads(line) for line in paths['qmp'].read_text().splitlines()]
        report=cpu_cost.reduce(samples,replay['samples'],observation,packets,owned['clock_ticks'])
        report['raw_sha256']={name:digest(path) for name,path in paths.items()}
        (args.output/(label+'-cost.json')).write_text(json.dumps(report,indent=2)+'\n')
        reports.append(report)
    comparison=cpu_cost.compare(*reports)
    comparison.update(precollection_plan_sha256=digest(matrix/'precollection-plan.json'),
                      reducer_sha256=digest(Path(cpu_cost.__file__)),
                      scope='observed unchanged-marker workload CPU cost; source/pin admission is separately retained')
    (args.output/'comparison.json').write_text(json.dumps(comparison,indent=2)+'\n')
    print(json.dumps(comparison,indent=2))
    return 0 if comparison['passed'] else 1


if __name__=='__main__':raise SystemExit(main())
