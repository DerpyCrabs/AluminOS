#!/usr/bin/env python3
"""Describe repeated matched runs without dropping slow runs or pooling away variance.

Input files must be independent trace_samples.py replays. This summary does not
verify fixture/topology equivalence or establish a population-level speedup.
"""
import argparse
import json
import statistics
from pathlib import Path
from trace_samples import summary


def validate(report):
    if report.get('endpoint')!='QEMU resource_flush marker proxy' or report.get('clock')!='host gettimeofday, microseconds':
        raise ValueError('different endpoint/clock or missing independent replay metadata')
    samples=report['samples']
    if len(samples)!=400 or any(s.get('kind') not in ('key','wheel') or s.get('accepted') is not True
                              or type(s.get('latency_us')) is not int or s['latency_us']<0 for s in samples):
        raise ValueError('require all 400 accepted nonnegative samples')
    if len({s['input_index'] for s in samples})!=400:
        raise ValueError('duplicate input index')
    computed=summary(samples)
    if computed!=report['summary'] or not all(s['complete'] for s in computed.values()):
        raise ValueError('incomplete or inconsistent summary')
    return computed


def compare(native,linux):
    if not native or len(native)!=len(linux):
        raise ValueError('require equal nonempty ordered run lists')
    runs={'native':[validate(r) for r in native],'linux':[validate(r) for r in linux]}
    events={}
    for kind in ('key','wheel'):
        event={}
        for system,summaries in runs.items():
            row={}
            for percentile in ('p50_us','p99_us'):
                values=[s[kind][percentile] for s in summaries]
                row[percentile+'_by_run']=values
                row[percentile+'_range']=[min(values),max(values)]
                row[percentile+'_median_of_runs']=statistics.median(values)
            event[system]=row
        for p in ('p50','p99'):
            a=event['native'][p+'_us_by_run'];b=event['linux'][p+'_us_by_run']
            event['native_over_linux_'+p+'_by_pair']=[x/y if y else None for x,y in zip(a,b)]
            event['all_pairs_native_'+p+'_not_greater']=all(x<=y for x,y in zip(a,b))
        events[kind]=event
    return {'runs_per_system':len(native),'events_per_kind_per_run':200,'events':events,
            'scope':'descriptive run-level variation; no run selection, pooled percentile, significance or equivalence claim'}


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--native',action='append',type=Path,required=True)
    parser.add_argument('--linux',action='append',type=Path,required=True)
    parser.add_argument('--output',type=Path,required=True)
    args=parser.parse_args()
    if args.output.exists():parser.error('output must be new')
    paths=args.native+args.linux
    if len({p.resolve() for p in paths})!=len(paths):parser.error('a run cannot be counted twice')
    result=compare([json.loads(p.read_text()) for p in args.native],
                   [json.loads(p.read_text()) for p in args.linux])
    result['inputs']={'native':[str(p) for p in args.native],'linux':[str(p) for p in args.linux]}
    args.output.write_text(json.dumps(result,indent=2)+'\n')
    print(json.dumps(result,indent=2))

if __name__=='__main__':main()
