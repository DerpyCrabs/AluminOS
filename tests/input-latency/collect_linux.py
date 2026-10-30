#!/usr/bin/env python3
"""Collect serialized physical trials through the stock Linux4 VM QMP socket.

Run on the QEMU host after loading the same fixture in stock Ladybird.
The host trace supplies both latency endpoints. Screenshots validate the marker
only after the response; their delivery time is never the photon timestamp.
"""
import argparse
import hashlib
import json
import random
from pathlib import Path
import time
from PIL import Image
from trace_samples import parse_trace, correlate, covers, summary
from qmp_client import QMP


def wait_for(function, seconds=5):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = function()
        if result is not None:
            return result
        time.sleep(.005)
    raise TimeoutError('measurement barrier timed out')


def rows(path):
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines(keepends=True) if line.endswith('\n')]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('run', type=Path)
    parser.add_argument('--trace',type=Path)
    parser.add_argument('--qmp',type=Path,required=True)
    parser.add_argument('--marker',default='13,103')
    parser.add_argument('--seed',type=int,default=3)
    parser.add_argument('--events', type=int, default=200, help='attempts per kind; acceptance always requires 200')
    options = parser.parse_args()
    timing=random.Random(options.seed)
    root = options.run.resolve()
    assert 1 <= options.events <= 200
    marker=tuple(map(int,options.marker.split(',')))
    qmp=QMP(options.qmp,root/'collector-qmp.jsonl')
    raw = root / 'input-latency-trials.jsonl'
    assert not raw.exists(), 'refuse to mix trials from separate collections'
    def trace():
        text = (options.trace or root / 'input-latency.trace').read_text()
        # Only newline-committed trace records are visible to the observer.
        return parse_trace(text[:text.rfind('\n') + 1])
    def input_events(events):
        before = len([r for r in trace() if 'input_index' in r])
        qmp.command('input-send-event',{'events':events})
        wait_for(lambda: next((r for r in trace() if r.get('input_index') == before), None))
        return before
    def tap(events):
        input_events(events[:1])
        time.sleep(.05)
        input_events(events[1:])
    request = 0
    def capture():
        nonlocal request
        request += 1
        path=root/f'latency-screen-{request:04}.ppm'
        begin=len(trace())
        qmp.command('screendump',{'filename':str(path)})
        record={'request':request,'capture_trace_begin':begin,'capture_trace_end':len(trace()),'capture':path.name}
        with Image.open(path) as image:
            png = root / f'latency-capture-{request:04}.png'
            image.save(png)
            pixel = image.convert('RGB').getpixel(marker)
        record.update(capture=png.name, capture_sha256=hashlib.sha256(png.read_bytes()).hexdigest())
        return record, pixel
    def move(x,y):
        return [{'type':'abs','data':{'axis':axis,'value':round(value*32767/extent)}}
                for axis,value,extent in [('x',x,1023),('y',y,767)]]
    def button(name):
        return [{'type':'btn','data':{'button':name,'down':down}} for down in (True,False)]
    key = [{'type':'key','data':{'key':{'type':'qcode','data':'a'},'down':down}} for down in (True,False)]
    time.sleep(.5)
    initial, pixel = capture()
    assert pixel == (0,0,0), f'fixture is not fresh: {pixel}'
    # Explicit unmeasured physical warm-up. Preserve both inputs in the trace.
    input_events(move(200,250))
    tap(button('left'))
    tap(key)
    time.sleep(.25)
    tap([{'type':'key','data':{'key':{'type':'qcode','data':'backspace'},'down':down}} for down in (True,False)])
    time.sleep(.5)
    warmup, pixel = capture()
    assert pixel == (2,0,64), f'warm-up did not complete: {pixel}'
    (root/'input-latency-warmup.json').write_text(json.dumps(dict(warmup,sequence=2,unmeasured_key_events=2))+'\n')
    sequence = 2
    (root/'input-latency-config.json').write_text(json.dumps({'events_per_kind':options.events,'seed':options.seed,'inter_trial_delay_seconds':[.04,.10],'warmup_key_events':2,'release_policy':'after-capture','wheel_focus':'panel'},indent=2)+'\n')
    samples = []
    for kind in ('key','wheel'):
        input_events(move(200,250 if kind == 'key' else 500))
        tap(button('left')) # focus the target; no textarea caret during wheel trials
        time.sleep(.25)
        for attempt in range(options.events):
            events = key if kind == 'key' else button('wheel-down' if attempt % 2 == 0 else 'wheel-up')
            before_rgb=pixel
            index = input_events(events[:1])
            injected = next(r for r in trace() if r.get('input_index') == index)
            floor=injected['line']
            unchanged=[]
            try:
                while True:
                    wait_for(lambda: next((r for r in trace() if r['line'] > floor and
                                            r['event'] == 'virtio_gpu_cmd_res_flush' and covers(r['rect'],marker)),None))
                    record, pixel = capture()
                    if pixel != before_rgb:
                        break
                    unchanged.append(record)
                    floor=record['capture_trace_end']
                    if len(unchanged)>8:raise RuntimeError('too many unchanged marker captures')
                trial = dict(record,kind=kind,input_index=index,expected_sequence=sequence+1,
                             marker_point=list(marker),before_rgb=list(before_rgb),unchanged_captures=unchanged)
                result = correlate(trace(),trial,pixel,[before_rgb]*len(unchanged))
                with raw.open('a') as f:
                    f.write(json.dumps(trial)+'\n')
            finally:
                input_events(events[1:]) # never leave a physical key held on failure
            samples.append(result)
            sequence = pixel[0] + 256*pixel[1]
            print(json.dumps(dict(attempt=attempt,**result)),flush=True)
            if not result['accepted']:
                raise RuntimeError(f'causal validation failed; retain trial: {result}')
            time.sleep(timing.uniform(.04,.10))
    report = {'samples':samples,'summary':summary(samples),'scope':'stock Linux4 collection; fixture/viewport metadata retained separately'}
    (root/'input-latency-results.json').write_text(json.dumps(report,indent=2)+'\n')
    qmp.close()
    print(json.dumps(report['summary'],indent=2),flush=True)


if __name__ == '__main__':
    main()
