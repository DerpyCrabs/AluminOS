#!/usr/bin/env python3
"""Summarize retained native JSONL evidence; never execute a benchmark locally."""
import collections, json, math, pathlib, statistics, sys
source, target = map(pathlib.Path, sys.argv[1:])
rows = [json.loads(line) for line in source.read_text().splitlines()
        if line.startswith('{"benchmark":"native-mapping-v1"')]
assert len(rows) == 2016, f'incomplete matrix: {len(rows)}'
keys = {(r['bytes'], r['live'], r['trial'], r['operation']) for r in rows}
assert len(keys) == len(rows), 'duplicate samples'
assert all(r['ns'] >= 0 for r in rows)
groups = collections.defaultdict(list)
for r in rows:
    if r['trial'] >= 0:
        groups[(r['bytes'], r['live'], r['operation'])].append(r['ns'])
assert len(groups) == 84 and all(len(v) == 21 for v in groups.values())
target.mkdir(parents=True, exist_ok=True)
(target/'raw.jsonl').write_text(''.join(json.dumps(r, separators=(',', ':'))+'\n' for r in rows))
summary = [dict(bytes=b, live=l, operation=o, n=len(v), median_ns=statistics.median(v),
                p95_ns=sorted(v)[math.ceil(.95*len(v))-1]) for (b,l,o),v in sorted(groups.items())]
(target/'summary.json').write_text(json.dumps(summary, indent=2)+'\n')
