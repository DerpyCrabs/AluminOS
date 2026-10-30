#!/usr/bin/env python3
"""Strict offline correlation of QEMU host-clock input/flush traces.

A sample is accepted only when exactly one marker-covering flush follows its
QMP input before a verified capture. Multiple candidate flushes are ambiguous,
not permission to choose the fastest one. Collection is a separate step.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re

LINE = re.compile(r'^(\d+)@(\d+)\.(\d{6}):(\w+) (.*)$')
FLUSH = re.compile(r'^res 0x([0-9a-f]+), w (\d+), h (\d+), x (\d+), y (\d+)$')


def parse_trace(text):
    records = []
    previous = 0
    input_index = 0
    for line_number, line in enumerate(text.splitlines(), 1):
        match = LINE.fullmatch(line)
        if not match:
            raise ValueError(f'unrecognized trace line {line_number}')
        tid, seconds, micros, event, payload = match.groups()
        stamp = int(seconds) * 1_000_000 + int(micros)
        if stamp < previous:
            raise ValueError(f'host realtime clock regressed at line {line_number}')
        previous = stamp
        row = {'line': line_number, 'host_us': stamp, 'thread': int(tid), 'event': event}
        if event == 'qmp_enter_input_send_event':
            row.update(input_index=input_index, arguments=json.loads(payload))
            input_index += 1
        elif event == 'virtio_gpu_cmd_res_flush':
            flush = FLUSH.fullmatch(payload)
            if not flush:
                raise ValueError(f'invalid flush at line {line_number}')
            resource, width, height, x, y = flush.groups()
            row.update(resource=int(resource, 16), rect=list(map(int, (x, y, width, height))))
        else:
            raise ValueError(f'unexpected trace event {event}')
        records.append(row)
    return records


def covers(rect, point):
    x, y, width, height = rect
    px, py = point
    return x <= px < x + width and y <= py < y + height


def correlate(records, trial, pixel, unchanged_pixels=()):
    """Return evidence or rejection; capture is serialized after input.

    capture_trace_begin/end are complete trace line counts immediately before
    requesting and after acknowledging a QMP screendump. marker_rgb is sampled
    from that immutable captured image, not a DOM/evaluation result.
    """
    inputs = [r for r in records if r.get('input_index') == trial['input_index']]
    if len(inputs) != 1:
        raise ValueError('missing/nonunique input')
    injected = inputs[0]
    begin, end = trial['capture_trace_begin'], trial['capture_trace_end']
    if not injected['line'] <= begin <= end <= len(records):
        raise ValueError('invalid capture trace bounds')
    window = [r for r in records if injected['line'] < r['line'] <= end]
    result = {'kind': trial['kind'], 'input_index': trial['input_index'],
              'input_host_us': injected['host_us'], 'accepted': False}
    events = injected['arguments'].get('events', [])
    presses = [e for e in events if e.get('data', {}).get('down') is True]
    expected_type = 'key' if trial['kind'] == 'key' else 'btn'
    if trial['kind'] not in ('key', 'wheel') or len(presses) != 1 or presses[0].get('type') != expected_type:
        raise ValueError('trial is not a single physical input')
    if trial['kind'] == 'wheel' and presses[0]['data'].get('button') not in ('wheel-up', 'wheel-down'):
        raise ValueError('trial is not a vertical wheel notch')
    all_candidates = [r for r in window if r['event'] == 'virtio_gpu_cmd_res_flush' and covers(r['rect'], trial['marker_point'])]
    proofs = trial.get('unchanged_captures', [])
    if len(proofs) != len(unchanged_pixels):
        raise ValueError('unchanged captures must be independently decoded')
    floor = injected['line']
    before = trial.get('before_rgb')
    if proofs and (not before or before[0]+256*before[1] != trial['expected_sequence']-1):
        raise ValueError('invalid pre-input marker sequence')
    for proof, old_pixel in zip(proofs, unchanged_pixels):
        pbegin, pend = proof['capture_trace_begin'], proof['capture_trace_end']
        if not floor <= pbegin <= pend <= begin or tuple(old_pixel) != tuple(before):
            raise ValueError('invalid unchanged-marker proof')
        if any(pbegin < r['line'] <= pend for r in all_candidates):
            result['rejection'] = 'marker flushed during unchanged capture'
            return result
        floor = pend
    candidates = [r for r in all_candidates if r['line'] > floor]
    result['unchanged_candidate_lines'] = [r['line'] for r in all_candidates if r['line'] <= floor]
    result['candidate_lines'] = [r['line'] for r in candidates]
    if any(r['event'] == 'qmp_enter_input_send_event' for r in window):
        result['rejection'] = 'overlapping input'
    elif len(candidates) != 1:
        result['rejection'] = 'missing or ambiguous marker flush'
    elif candidates[0]['line'] > begin:
        result['rejection'] = 'marker flushed during capture'
    else:
        sequence = trial['expected_sequence']
        expected = (sequence & 255, (sequence >> 8) & 255, 64 if trial['kind'] == 'key' else 128)
        if not 1 <= sequence <= 65535 or tuple(pixel) != expected:
            result['rejection'] = 'captured marker does not match input sequence'
        else:
            flush = candidates[0]
            result.update(accepted=True, flush_host_us=flush['host_us'],
                          latency_us=flush['host_us'] - injected['host_us'],
                          resource=flush['resource'], rect=flush['rect'])
    return result


def summary(samples, required=200):
    report = {}
    for kind in ('key', 'wheel'):
        rows = [r for r in samples if r['kind'] == kind]
        values = sorted(r['latency_us'] for r in rows if r['accepted'])
        item = {'accepted': len(values), 'rejected': len(rows) - len(values), 'complete': len(values) == required}
        if values:
            item.update(p50_us=values[math.ceil(.50 * len(values)) - 1],
                        p99_us=values[math.ceil(.99 * len(values)) - 1])
        report[kind] = item
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('trace', type=Path)
    parser.add_argument('trials', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    if args.output.exists():
        parser.error('output must be new')
    from PIL import Image
    records = parse_trace(args.trace.read_text())
    samples = []
    seen = set()
    for line in args.trials.read_text().splitlines():
        trial = json.loads(line)
        if trial['input_index'] in seen:
            raise ValueError('duplicate trial input')
        seen.add(trial['input_index'])
        def decode(record):
            capture = args.trials.parent / record['capture']
            if hashlib.sha256(capture.read_bytes()).hexdigest() != record['capture_sha256']:
                raise ValueError('capture hash mismatch')
            with Image.open(capture) as image:
                return image.convert('RGB').getpixel(tuple(trial['marker_point']))
        pixel=decode(trial)
        unchanged=[decode(record) for record in trial.get('unchanged_captures',[])]
        samples.append(correlate(records, trial, pixel, unchanged))
    result = {'endpoint': 'QEMU resource_flush marker proxy', 'clock': 'host gettimeofday, microseconds',
              'samples': samples, 'summary': summary(samples)}
    args.output.write_text(json.dumps(result, indent=2) + '\n')
    print(json.dumps(result['summary'], indent=2))
    return 0 if all(r['complete'] for r in result['summary'].values()) else 1


if __name__ == '__main__':
    raise SystemExit(main())
