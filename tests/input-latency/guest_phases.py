#!/usr/bin/env python3
"""Supplement host samples with ordered native guest phase intervals.

Never subtract a guest timestamp from a host timestamp. Require complete
receipt counts and an exact guest-flush signature match to the host suffix.
A paint is usable only when unique since both receipt and the preceding flush.
This is diagnostic attribution, not an instrumented browser-frame identity.
"""
import argparse
import json
import math
import re
from pathlib import Path
from trace_samples import parse_trace


def correlate_guest(serial,trace,samples):
    receipts=[(int(ns),events) for ns,events in re.findall(r'physical-input ns=(\d+) events=(.*)',serial)]
    paints=[int(ns) for ns in re.findall(r'input-latency stage=paint-complete ns=(\d+) handle=\d+',serial)]
    flushes=[(int(ns),int(resource),list(map(int,(x,y,w,h)))) for ns,resource,x,y,w,h in re.findall(
        r'input-latency stage=flush-issued ns=(\d+) resource=(\d+) rect=(\d+),(\d+),(\d+),(\d+)',serial)]
    if not flushes:raise ValueError('missing guest flushes')
    for values in ([r[0] for r in receipts],paints,[f[0] for f in flushes]):
        if values!=sorted(values):raise ValueError('guest phase clock/order regression')
    host=[r for r in trace if r['event']=='virtio_gpu_cmd_res_flush']
    if len(host)<len(flushes):raise ValueError('more guest than host flushes')
    host=host[-len(flushes):]
    if [(r['resource'],r['rect']) for r in host]!=[(r,rect) for _,r,rect in flushes]:
        raise ValueError('guest/host flush signatures do not match the complete suffix')
    mapping={r['line']:i for i,r in enumerate(host)}
    # Collector performs one warm-up a and Backspace, then the measured a keys.
    keys=[ns for ns,events in receipts if "Key { key: Us('a'), state: Pressed }" in events]
    backspace=[ns for ns,events in receipts if 'Key { key: Backspace, state: Pressed }' in events]
    wheels=[ns for ns,events in receipts if re.search(r'Scroll \{ axis: Y, steps: -?1 \}',events)]
    kinds={kind:[s for s in samples if s['kind']==kind] for kind in ('key','wheel')}
    if len(kinds['key'])+len(kinds['wheel'])!=len(samples) or not all(s['accepted'] for s in samples):
        raise ValueError('unknown or rejected host sample')
    if len(keys)!=len(kinds['key'])+1 or len(wheels)!=len(kinds['wheel']) or len(backspace)!=1:
        raise ValueError('missing/extra guest receipt or warm-up')
    if len(keys)<2 or not keys[0]<backspace[0]<keys[1]:raise ValueError('warm-up ordering')
    result=[]
    for kind,times in [('key',keys[1:]),('wheel',wheels)]:
        for sample,receipt in zip(kinds[kind],times):
            if len(sample['candidate_lines'])!=1:raise ValueError('ambiguous host endpoint')
            index=mapping.get(sample['candidate_lines'][0])
            if index is None:raise ValueError('host endpoint outside guest flush suffix')
            flush=flushes[index][0]
            previous=flushes[index-1][0] if index else 0
            candidates=[ns for ns in paints if max(receipt,previous)<=ns<=flush]
            if len(candidates)!=1:raise ValueError('paint attribution absent/ambiguous')
            paint=candidates[0]
            result.append(dict(kind=kind,input_index=sample['input_index'],receipt_ns=receipt,paint_ns=paint,
                flush_issued_ns=flush,receipt_to_paint_ns=paint-receipt,paint_to_flush_ns=flush-paint,
                receipt_to_flush_ns=flush-receipt))
    return result


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('run',type=Path)
    parser.add_argument('output',type=Path)
    args=parser.parse_args()
    if args.output.exists():parser.error('output must be new')
    replay=json.loads((args.run/'offline-results.json').read_text())
    rows=correlate_guest((args.run/'serial.log').read_text(),
                         parse_trace((args.run/'input-latency.trace').read_text()),replay['samples'])
    summary={}
    for kind in ('key','wheel'):
        selected=[r for r in rows if r['kind']==kind]
        row={'count':len(selected)}
        for field in ('receipt_to_paint_ns','paint_to_flush_ns','receipt_to_flush_ns'):
            values=sorted(r[field] for r in selected)
            row[field]={'p50':values[math.ceil(.5*len(values))-1],'p99':values[math.ceil(.99*len(values))-1]}
        summary[kind]=row
    args.output.write_text(json.dumps({'samples':rows,'summary':summary,
        'scope':'guest-only intervals; unique paint after previous flush, not explicit browser-frame identity'},indent=2)+'\n')
    print(json.dumps(summary,indent=2))

if __name__=='__main__':main()
