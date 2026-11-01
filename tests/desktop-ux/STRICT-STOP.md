# Opt-in standalone functional stop contract

This is a HOST source checkpoint, not a prepared execution plan or guest
release. The existing Google retirement failure remains unresolved. Frozen
GUEST678/116, prior plans, fixtures, images, and raw outcomes remain unchanged.

`arm.py run` accepts both `--strict-stop-plan` and
`--strict-stop-plan-sha256`. Neither is selected from the environment. Without
both explicit arguments, the historical default continues failed stages and
uses the original cleanup path. Supplying just one argument is an error.

The sealed metadata is a closed object with `schema: 1`,
`kind: "standalone-reserve-functional"`, `strict_stop: true`, all 11 ordered
`required_stages`, the exact `invocation`, and a `files` list. Invocation binds
canonical image/backend/runtime/output paths and width/height. Each file row
contains only canonical absolute `path` and lowercase SHA-256. Duplicate keys,
paths, missing source/input pins, changed bytes, symlinks, and malformed or
wrong-hash metadata reject before children start. Required source pins include
arm/Flow/stop, oracle/display/metrics, clipboard/listing, fixture admission, the
imported image/media/audio helpers, and the executed HTTPS gateway;
image JSON, backend inputs, and runtime manifest are mandatory. A future
reviewed prepared plan must also include actual fixture ownership/mode receipt,
TLS/FAT closure and native/client manifest pins, with their independent
semantic admission. This generic metadata parser does not replace those gates.
Rejected explicit admission retains an unavailable-peer receipt on the original
exception and CLI stderr, without claiming or writing an output directory.

One per-session state records the first failure before unwinding. Physical
input is guarded at Flow and ARM Session boundaries. Pending predicate
`ValueError` remains nonterminal until the wait deadline; propagated helper,
native/product, timeout and unhandled failures stop input. The legacy row
fallback is disabled only in strict mode after a locator failure. Text/audio
skip finally-close input after failure; native cleanup stops at the first
failed close. A malformed existing audio prefix also stops before any open
input in strict mode; the default retains its prior fallback. Remaining
required stages are blocked without invocation.
Receipts preserve completed stages, first error, diagnostic, and teardown
errors separately; any stop keeps the whole gate false. Final `whole_gate_passed`
also requires successful owned VM and host-process cleanup; stage success alone
does not qualify it. The root result/stop receipts are refreshed after teardown.

Constructor/preflight and context exceptions use the existing owned peer once
before quit/reap. The attempt flag is set before observation. Existing QMP
diagnostics retain their three-second deadline and retire a poisoned reader.
No usable peer records unavailability; no second connection is opened. Strict
startup owns even the partially initialized adapter, and cleanup closes its
socket if handshake/adapter close fails. Diagnostic and teardown failures do
not replace the original failure or skip other owned cleanup. Preexisting
output/run directories are never claimed or overwritten after admission fails.

Source-only Spark1 verification is retained under
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/strict-stop-source04/`:
28 strict controls passed. Source03 retained 14 affected ARM controls and one
actual corrected03 normal/modal replay passing alongside the then-current 27
strict controls (42 total). The new controls include a
real socket-pair partial reply reaching the existing three-second deadline,
once-only observation and owned mock-process reap; no VM or service is used.
Earlier source02 passed navigation, listing, clipboard, and oracle controls;
its missing ignored `source/target` setup failure and the successful isolated
rerun of the affected build-plan *mock* test remain retained. That test does
not execute a build. The intentional x86-only oracle skip remains explicit.
Source05 additionally verifies rejection receipts after the admission-only
followup; executable hashes and prior tested snapshots remain retained for
source-equivalence review.
The final source06 strict suite has 29 passing controls, adding the existing
audio-prefix failure path found during the repeated-pattern audit.
Source07's six admission controls additionally enforce pins for the imported
root helpers and gateway; they execute no gateway or service.

Reproduce on Spark1 in an isolated HOST source checkout, with its ignored
`target/` present:

```sh
PYTHONPATH=tests/desktop-ux python3 -B -m unittest test_strict_stop test_arm -v
```

For the retained actual corpus, run `test_listing_ready.ActualCorrected03`
with `ALUMINOS_CLIPBOARD_CAPTURE_ROOT` naming corrected03's reserve `vm/`.
No new functional plan/admission hash, writable fixture/state, certificate,
FAT, backend/schema service, image build, or guest was prepared in this tranche.
