#!/usr/bin/env python3
"""Summarize retained genuine results and cumulative diagnostic samples.

This reads evidence only. It never changes workload, scores, or acceptance.
Usage: analyze-results.py label=/path/to/evidence [...]
"""
import hashlib
import json
from pathlib import Path
import re
import statistics
import sys


def fields(line):
    return {k: int(v) for k, v in re.findall(r'([\w-]+)=(\d+)', line)}


def summarize(label, directory):
    root = Path(directory)
    data = json.loads((root/'speedometer-result.json').read_text())
    serial = (root/'serial.log').read_text()
    values = data['measuredValues']
    result = dict(label=label, directory=str(root), displayed_score=data['resultNumber'],
        confidence=data['confidence'], observations=data['observations'],
        iteration_scores=[v['score'] for v in values], phases_ms_per_iteration={},
        evidence_sha256={name: hashlib.sha256((root/name).read_bytes()).hexdigest()
                         for name in ('speedometer-result.json', 'serial.log')})
    for phase in ('Sync', 'Async'):
        times = [sum(step['tests'][phase] for suite in v['tests'].values()
                     for step in suite['tests'].values()) for v in values]
        result['phases_ms_per_iteration'][phase] = dict(mean=statistics.mean(times), values=times)
    errors = [s for s in serial.splitlines() if 'Uncaught' in s or 'uncaught' in s or 'TypeError' in s]
    result['error_line_count'] = len(errors)
    result['error_examples'] = list(dict.fromkeys(errors))[:3]
    samples = {}
    telemetry = {}
    for line in serial.splitlines():
        if line.startswith('AluminOS-retention gc completed='):
            telemetry['gc-retention'] = fields(line)
        for name in ('owned-mapping-time', 'native-presentation', 'service-poll'):
            if 'browser-native '+name+' ' in line:
                telemetry[name] = fields(line)
        if line.startswith('AluminOS-runtime-profile '):
            row = fields(line)
            category = re.search(r' category=([\w-]+)', line).group(1)
            samples.setdefault(row['sample-ns'], {})[category] = row
    result['last_cumulative_native_telemetry'] = telemetry
    if samples:
        complete = [(stamp, rows) for stamp, rows in samples.items() if len(rows) == 7]
        result['profile_complete_sample_count'] = len(complete)
        if complete:
            stamp, rows = complete[-1]
            result['profile_last_sample'] = rows
            result['profile_caveat'] = 'Cumulative wall time including startup and loading; active intervals and uninstrumented work absent. Inclusive categories overlap. Presentation category is uninstrumented. Sample precedes benchmark completion; not CPU time or a complete benchmark decomposition.'
    return result


if __name__ == '__main__':
    print(json.dumps([summarize(*arg.split('=', 1)) for arg in sys.argv[1:]], indent=2))
