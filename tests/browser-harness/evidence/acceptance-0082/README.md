# Fresh x86 browser verification

The complete command passed on Spark2 with wrapper exit **0**:

```sh
./scripts/remote.sh test --target x86_64 --case browser --timeout 290
```

- Fresh checkout: `/home/crab/Projects/AluminOS-runs/run.V8S2ay3t`.
- Invocation: `run-1793068749454244473-2943182`.
- Guest: `x86_64-browser-1793068771251664708-2943182`.
- Local retained originals: `target/remote-evidence/spark-2/run.V8S2ay3t/`.
- Exact source, ELF, serial, QMP and capture hashes: [runtime-identities.json](runtime-identities.json).
- Kernel SHA-256: `f595580c5d95a081f5e54bcb218c5c565e8c6fd69820fece21e91aebcb18c765`.

The command provisioned frozen real archives/resources, built the release kernel,
checked ELF layout, and ran focused Browser/shared harness, real HTTPS fixture
and architecture policy checks. Five Browser tests, 17 shared library tests,
six binary tests and three harness contract tests passed; the deliberately
excluded real-QEMU host fixture and unrelated test remain ignored. Actual QEMU
execution is the separately retained guest, not that ignored fixture.

The guest loaded the host's genuine HTTPS `/browser` page through the native
network/TLS/owner bindings. The host nonce/request/response evidence, exact input
sequence, bootstrap register/tree/ACPI records, certificate validity and clock
continuity all passed. `clock-finish.txt` records 221.608931088 seconds within the
unchanged 300-second bound and `result=Ok(())`. The guest classifier records
38 acknowledged physical inputs, all capture gates, no timeout, exact
`host-qmp-quit`, acknowledged quit and process exit zero. The wrapper itself
then finished successfully, including post-guest parsers and final clock check.

All five actual captures were visually inspected. PNGs here are lossless viewing
conversions of the retained QMP PPMs; raw PPM hashes are in the identity file:

1. [Empty controls](browser-baseline.png).
2. [Actual source DOM focus](browser-source-focus.png).
3. [Transient acute preedit and native blue underline](browser-preedit.png).
4. [Committed café, empty focused destination](browser-focus.png).
5. [café in both actual textareas and green DOM equality indicator](display.png).

No DOM injection, synthetic guest raster, or serial success marker substitutes
for this interaction. The page itself handles ordinary focus/input events and
sets its indicator only for exact values. Pixel verification is not OCR. The
finite scenario also survives unset paste, empty undo and cancelled beforeinput.

A read-only comparison of 609 source/code files against `source-manifest.json`
found **no differences**. Documentation/evidence added afterward does not alter
the executed implementation. No local builds/tests/VMs or ARM target runs were
performed; build jobs were bounded to eight on Spark.

## Retained failures and corrections

- `run.ZwVo8tzt`: guest interaction/teardown passed, aggregate failed because
  the network clock allowlist rejected Browser input. Exact Browser command/ACK
  validation now precedes the unchanged clock continuity gate. The old result
  remains failed; retained-log host correction is separate.
- `run.O7EFDOLP`: final destination stayed empty and the guest later terminated
  on owned-mapping preflight Capacity. No capacity limit was enlarged or relaxed.
- `run.b8taCUFU`: destination-focus-gated guest ultimately passed, but aggregate
  failed because bootstrap parsers expected kernel TEST output. Explicit Browser
  parser mode now checks startup ordering without claiming interaction success.
  An intermediate empty-source screenshot was not the final guest outcome.
- `run.7rLqPoe9`: parent cancelled the run after its fixture/QEMU had launched;
  those exact orphaned children were subsequently stopped. No acceptance claimed.
- `run.j1mlS9mI`: fixture port was occupied by that cancelled run; startup failed
  before its guest launch. Port/process cleanup preceded the successful retry.

The host regression logs here preserve wrong-release, focus-order and raster
negative controls, actual wire peer checks, real HTTPS fixture verification,
clock-transcript correction, and explicit bootstrap parser positive/negative
cases. Earlier result files were never overwritten.

## Limits

This is parent verification, **not an independent runtime audit**. It establishes
the finite x86 demo only. Owned mappings still have bounded capacity; the earlier
exhaustion is a real limitation for sustained browsing. General browser recovery,
arbitrary sites, cross-application clipboard, additional IME engines, performance
comparisons, suspended ARM work and full architectural/milestone acceptance remain
outside this result. Browser remains outside the historical default `ALL` suite.
