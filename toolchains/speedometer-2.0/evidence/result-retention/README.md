# Native result retention scaffolding verification

Fresh Spark3 retained tree:
`/home/crab/Projects/AluminOS-runs/speedometer20-result-tests.DG3Sj55Q`.
Pinned nightly-2026-10-26, CARGO_BUILD_JOBS=2, coordinated after the integrated
max8 compiler slot was released:

```
cargo +nightly-2026-10-26 test --locked -p xtask --test browser_speedometer
```

Result: four tests passed; the real-server test remained ignored because its
unchanged path already passed separately. Log and source identities are retained.
No guest or benchmark was executed by these tests.

The two parser tests use explicitly synthetic structural fixtures with a title
stating they are not benchmark results. No synthetic result JSON or score is
retained as an observation artifact. They test preservation of original UTF-8
JSON, newline commitment, truncated/malformed data, exact length/cap, duplicates
including escaped key aliases, numeric overflow, wrong version/URL/selection,
wrong default counts/viewport/unit, missing iterations/suites/official steps,
invalid nested Sync/Async/total and nonpositive summary measurements.

`capture_speedometer20_result` performs no I/O or score calculation. It returns
None while pending and the exact original JSON bytes after strict validation of
one complete native report. It requires the pinned default 2.0 identities: ten
iterations, sixteen exact enabled suites, three exact named steps per suite,
480 completed steps, runs/min and the exact local URL. Finite body measurements
and finite positive official result/iteration statistics are checked directly.
No score, total, sum or mean is recomputed or substituted.

The Speedometer-only QMP wrapper stores a validated result once, requests a new
actual final scanout, and reuses existing ACK/failure handling followed by owned
QMP quit. The Google wrapper remains on the no-result diagnostic path. main.rs
hashes retained speedometer-result.json even if subsequent QMP handling fails.
Diagnostic outcome wording distinguishes a retained schema-validated JSON from
an accepted benchmark; classifier remains unverified pending genuine rendering
and full acceptance review. No automatic Start Test input was added.

The parent's concurrent integrated candidate6 build compiled the initial
checkpoint successfully. The final focused run compiled subsequent parser key
uniqueness and main evidence-order updates. Actual result capture, final scanout
and teardown require the parent's real guest completion; this evidence does not
claim those outcomes.
