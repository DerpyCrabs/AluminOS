# Official Speedometer 3.1 input

Pinned upstream: https://github.com/WebKit/Speedometer/tree/1386415be8fef2f6b6bbdbe1828872471c5d802a

The official release/3.1 branch resolved to this revision on 2026-10-27.
GitHub lists no release packages. The exact upstream commit archive already
contains generated dist/build workloads. All 32 suite entry documents exist.
No npm installation, source modification, workload rebuild or browser run was
performed. index.html identifies 3.1; the development package has a stale alpha
version field. Development.md specifies a static HTTP server.

Run prepare.py on Spark3 (Python 3.12+) with a new destination path. It downloads
the pinned archive, verifies SHA256, safely extracts it and retains a complete
file hash manifest and preparation evidence. It launches no build jobs.

Prepared root on spark-3:
/home/crab/Projects/AluminOS-runs/speedometer-3.1-1386415/Speedometer-1386415be8fef2f6b6bbdbe1828872471c5d802a

Serve this whole root with index.html as directory index. Preserve nested
directory indexes and relative paths; serve .mjs as JavaScript MIME. The nearest
existing project server is xtask/https_fixture.py. Input preparation does not
constitute native guest acceptance.

## Existing upstream completion and capture interface

Source: pinned resources/main.mjs and resources/params.mjs.

- Start via visible .start-tests-button, benchmarkClient.start(), or query
  ?startAutomatically. globalThis.benchmarkClient is exposed by upstream.
- Defaults: 10 iterations, 800x600 workload viewport, raf measurement, default
  suites, no warmup suite, no shuffle. Retain exact URL/configuration.
- didFinishLastIteration(metrics) sets _isRunning=false, _hasResults=true and
  stores metrics. handleError also sets results state, so booleans alone do not
  establish success. Require #summary.valid and numeric #result-number, inspect
  expected iterations and preserve full metrics. #summary.invalid / Error fails.
- benchmarkClient.metrics is the existing public full-metrics getter.
  #download-full-json is the official Blob JSON export generated from
  _formattedJSONResult({modern:true}); classic JSON contains _measuredValuesList.
  #download-csv exports all metric values. Capture existing results in the native
  guest; do not fabricate scores or replace benchmark callbacks.

Evidence: evidence/prepared.json and evidence/files.sha256. From the remote
root, sha256sum -c ../files.sha256 verifies all 1118 unmodified upstream files.
No completed benchmark or score is claimed here.
