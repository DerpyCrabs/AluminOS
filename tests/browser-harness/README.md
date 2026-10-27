# Native browser harness contract checks

Run in an isolated checkout on Spark2 (native host tests, at most eight jobs):

```sh
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS=8
export BROWSER_HARNESS_FROZEN_INPUTS=/tmp/aluminos-browser-inputs/frozen
python3 tests/browser-harness/test_contract.py
python3 xtask/test_remote_display.py
cargo +nightly-2026-10-26 test -p xtask --bin xtask -- --include-ignored
cargo +nightly-2026-10-26 test -p xtask --lib
cargo +nightly-2026-10-26 test -p xtask --test launch --test network
```

The positive real-resource test is ignored in ordinary host suites because it
requires the frozen provisioner output; the explicit command above runs it.
No QEMU, kernel cross-build or guest execution is involved. The QMP unit tests
use their existing fake host process fixtures.

Retained evidence: `evidence/red.log` (two absent-wiring failures before
implementation), `evidence/green.log` (focused tests and existing regressions).
Runner checkout: Spark2 `/tmp/aluminos-browser-harness-0075`.

The temporary browser acceptance gate must stay failing until a genuine
browser rendering/input verifier replaces it. Tests intentionally assert this
unavailable status; update that assertion together with the real verifier.
