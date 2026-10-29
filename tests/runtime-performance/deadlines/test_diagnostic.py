#!/usr/bin/env python3
"""Check that trace markers preserve original code and require exact boundaries."""
import importlib.util
from pathlib import Path
root=Path(__file__).resolve().parents[3]
spec=importlib.util.spec_from_file_location('speedometer_server',root/'toolchains/speedometer-2.0/server.py')
server=importlib.util.module_from_spec(spec);spec.loader.exec_module(server)
original=(root/'toolchains/speedometer-2.0/evidence/source-contract/resources_benchmark-runner.js').read_bytes()
marked=server.deadline_diagnostic(original)
begin=b"    globalThis.__aluminos_deadline_phase(1);\n"
end=b"\n        globalThis.__aluminos_deadline_phase(0);"
assert marked.count(begin)==marked.count(end)==1
assert marked.replace(begin,b'').replace(end,b'')==original
assert marked.index(begin)<marked.index(b'    var startTime = now();')
assert marked.index(end)>marked.index(b'        var endTime = now();')
for bad in (b'', original+original, original.replace(b"'-async-end'",b"'-changed'")):
    try:server.deadline_diagnostic(bad)
    except ValueError:pass
    else:raise AssertionError('unauthenticated boundaries accepted')
print('diagnostic-only marker transform and source rejection passed')
