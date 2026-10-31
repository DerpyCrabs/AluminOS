#!/usr/bin/env python3
"""Fixed prospective legacy/deadline/legacy DOM-marker nonregression rule.

This does not qualify the original 50ms cap or authenticate source/topology
equivalence. Retain the separate precollection plan and source/pin receipts.
"""
import argparse
import json
from pathlib import Path
from compare_runs import validate


def compare(legacy1,deadline,legacy2):
    runs=[validate(report) for report in (legacy1,deadline,legacy2)]
    events={}
    for kind in ('key','wheel'):
        events[kind]={}
        for percentile in ('p50_us','p99_us'):
            first,candidate,last=[run[kind][percentile] for run in runs]
            # Exact integer comparison: candidate <= max(controls)*1.10+1000us.
            limit_tenths=max(first,last)*11+10000
            events[kind][percentile]={'legacy1':first,'deadline':candidate,'legacy2':last,
                'limit_us':limit_tenths/10,'passed':candidate*10<=limit_tenths}
    return {'events':events,'passed':all(row['passed'] for event in events.values() for row in event.values()),
        'rule':'each kind p50 AND p99 <= max(two legacy controls)*1.10+1ms; all400 accepted, zero rejected',
        'scope':'prospective unchanged DOM-marker nonregression only; original50ms cap and first glyph remain separate',
        'source_and_pin_equivalence':'must be authenticated separately'}


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('legacy1','deadline','legacy2','output'):parser.add_argument(name,type=Path)
    args=parser.parse_args();paths=[args.legacy1,args.deadline,args.legacy2]
    if len({path.resolve() for path in paths})!=3:parser.error('three distinct ordered runs required')
    if args.output.exists():parser.error('output must be new')
    result=compare(*[json.loads(path.read_text()) for path in paths])
    result['inputs']=[str(path) for path in paths]
    args.output.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
    return 0 if result['passed'] else 1


if __name__=='__main__':raise SystemExit(main())
