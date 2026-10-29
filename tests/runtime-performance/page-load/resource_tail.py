#!/usr/bin/env python3
"""Locate server-response tails in existing captures; never launch a guest."""
import argparse
import hashlib
import json
import pathlib
import platform

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('native', type=pathlib.Path)
p.add_argument('linux', type=pathlib.Path)
p.add_argument('--output', required=True, type=pathlib.Path)
a = p.parse_args()
assert platform.node() == 'spark-acb5'
targets = {
    '/speedometer/', '/speedometer/resources/main.css',
    '/speedometer/resources/main.js', '/speedometer/resources/benchmark-runner.js',
    '/speedometer/resources/benchmark-report.js', '/resources/statistics.js',
    '/speedometer/resources/tests.js', '/speedometer/resources/logo.png',
}
rows = []
for root in (a.native, a.linux):
    for file in sorted(root.glob('*-speedometer-*/measurement.json')):
        m = json.loads(file.read_text())
        native = m['configuration'].startswith('native')
        start = m['profile_start_ns'] if native else m['navigation_action_ns']
        end = m['profile_end_ns'] if native else m['final_frame_capture_ns']
        log = (pathlib.Path(m['guest'])/'https/requests.jsonl' if native
               else root/'linux-fixture/requests.jsonl')
        requests = [json.loads(line) for line in log.read_text().splitlines()]
        requests = [r for r in requests if r['target'] in targets
                    and start <= r['request_begin_ns'] <= end]
        assert len(requests) == len(targets)
        assert {r['target'] for r in requests} == targets
        assert all(r['status'] == 200 and r['clock'] == 'CLOCK_MONOTONIC'
                   and r['response_end_ns'] <= end for r in requests)
        last = max(r['response_end_ns'] for r in requests)
        row = dict(configuration=m['configuration'], trial=m['trial'],
                   duration_ms=m['duration_ms'],
                   last_server_write_ms=(last-start)/1e6,
                   server_write_to_final_lower_ms=max(0, m['duration_lower_ms']-(last-start)/1e6),
                   server_write_to_final_upper_ms=(end-last)/1e6,
                   resumed=sum(r['tls_session_reused'] for r in requests),
                   requests=requests,
                   inputs={str(f): hashlib.sha256(f.read_bytes()).hexdigest()
                           for f in (file, log)})
        rows.append(row)
        print(f"{m['configuration']} {m['trial']:02}: last write {row['last_server_write_ms']:.2f} ms; "
              f"remaining {row['server_write_to_final_lower_ms']:.2f}–{row['server_write_to_final_upper_ms']:.2f} ms; "
              f"resumed {row['resumed']}/8")
a.output.write_text(json.dumps(dict(rows=rows,
    limitation='Server write completion is not guest receive, HTTP completion, decoding or paint completion. '
               'The remaining interval includes transport/delivery, engine, raster, composition, presentation '
               'and observation. It cannot by itself assign the delay to any one subsystem.'), indent=2)+'\n')
