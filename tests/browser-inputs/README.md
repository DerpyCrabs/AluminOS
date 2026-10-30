# Real browser provisioning checks

Run on Spark2, from a checkout with the recorded source evidence:

```sh
python3 tests/browser-inputs/test_inputs.py toolchains/cxx/browser-inputs.py
python3 toolchains/cxx/browser-inputs.py /new/empty/browser-inputs
```

Defaults locate the previously built real archives under
`/home/crab/Projects/AluminOS-cxx-entry` and the genuine allocator bridge. Optional
`--entry-root` and `--bridge-object` relocate inputs but retain exact hashes.
No compilation occurs. The archive group excludes the final bridge object;
`resources.tar` is separately listed in the immutable input manifest.

Retained Spark2 result: two tests pass, checking order, byte/hash identity,
read-only outputs, provenance, output reuse, changed/missing inputs, collisions
and path escape. `red.log` records the absent implementation before writing it.
`provision.log` is empty on the successful actual invocation; its complete
manifest and provenance identify the frozen 406 MiB input set. The original
output remains `/tmp/aluminos-browser-inputs/frozen` on Spark2.

Goal1c source-provenance qualification (2026-10-30): five tests pass on spark-2,
including the exact historical x86 entry/header fixtures and rejection of implicit
fallback, wrong source hashes, mutated snapshots and unsafe selection paths.
The current shared ARM entry files and all browser archive/resource hashes remain
unchanged. Selected historical sources are named explicitly in freezer provenance.
The raw test transcript is retained under ignored `target/goal1c/`; guest browser
qualification is tracked separately in `tests/runtime-performance/smp/x86/`.

The executable delayed-ClientHello check exercises the actual fixture CLI modes
and certificate/hostname verification on isolated loopback ports. Legacy5s
rejects a6s-delayed handshake; Browser30s authenticates it and serves the genuine
nonce-bound HTML. Reproduce on spark-2:

```sh
python3 tests/browser-inputs/test_https_window.py --output target/https-window-new
```

The output must be new; it retains both expected-negative and positive cases,
certificates, responses and stdout/stderr. Final retained result:
`target/goal1c/https-window/passed-03/` locally (external runner archive also kept).
The complete guest Browser closure then passes as `run.ZXjzD0Wp`. Other fixture
modes keep their5s timeout; the Browser whole-run440s and authenticated clock450s
budgets, certificate validation and real request/response checks are unchanged.
