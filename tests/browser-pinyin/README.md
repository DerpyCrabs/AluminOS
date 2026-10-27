# Browser system-mode selection evidence

Focused snapshot: Spark3 `browser-pinyin.5xLksdGg`, nightly-2026-10-26,
`CARGO_BUILD_JOBS=8`. The regression uses the actual six-export bridge, genuine
Interaction service and existing allocator/foreign-release ownership checks.

```sh
cargo +nightly-2026-10-26 test --manifest-path tests/browser-interaction/Cargo.toml --target-dir target/browser-interaction
cargo +nightly-2026-10-26 test --locked -p xtask --test browser
```

`bridge-red.log` records missing Ctrl+Space behavior. `bridge-green.log` verifies
mode switching, duplicate/repeat suppression, owned nihao/你好 edits, cancellation
and return to Latin along with all existing release/terminal contract tests.
The harness independently encodes all physical commands and captures. It also
fixes the Browser test's explicit TextEvidence initializer left incomplete by
ADR0090's new pinyin field; no other explicit initializer was missing.

The guest pinyin phase verifies composition and cancellation, not Chinese DOM
rendering: the browser font bundle has no verified CJK fallback yet. All original
Latin/clipboard/resize assertions remain. No ARM work, local builds/tests, C++
archive edits or independent review are claimed.

## Preserved first run and source correction

`run.17pGIjhv`, invocation `run-1793075509614331315-4168783`, timed out at the
unchanged 290-second deadline with 54 ACKs. Its result and complete wrapper log
are retained here and its immutable artifacts remain under target/remote-evidence.
`partial-preedit-not-accepted.png` is a real capture, but shows only nih: it is
explicitly not complete pinyin evidence. The corrected barrier waits for a
complete post-presentation snapshot record before capturing.

Eight focused browser-seat tests now pass. The new test routes real key events
through Desktop, compares actual rendered frame bytes before/after, verifies
both commands survive, and ensures pointer/loss events still request repaint.
The final six QMP tests pass, including missing/partial/unterminated completion
records. These changes address the measured timeout/visual-verification failures;
no deadline or original accepted behavior is weakened.

The second run `run.2LgPkfeC` confirms full nihao in the authentic presented
snapshot and retained PNG, but still times out at 54 ACKs. It remains failed.
`guest-second-failure.log`, `guest-second-result.txt` and
`complete-preedit-second-timeout.png` preserve that distinction. The subsequent
bounded-drain change retains all commands while reducing per-key owner callbacks
and layout snapshots. Its missing-API red and nine passing routing tests are
retained as drain-red.log/drain-green.log. Final acceptance requires a fresh guest.

## Final real guest PASS

Command: `./scripts/remote.sh demo` (wrapper exit 0).
Spark2 checkout: `run.WV2xCSFs`.
Invocation: `run-1793076559326803326-169301`.
Guest: `x86_64-browser-1793076582133930587-169301`.
Kernel SHA256: `46e0f8a1e8d758c2db5f843891e29944fe69ff7392d9b818f9ebe5e8700833e8`.

The final result is `Ok(Pass)`: 66 acknowledged commands, seven verified capture
barriers, genuine HTTPS, clean acknowledged host quit and exit 0, no timeout.
The complete-evidence clock window is 263.419273121 seconds, below the unchanged
300-second limit. This is a test duration, not a Linux-relative benchmark claim.
The three bridge tests, nine routing tests, six browser harness tests and existing
focused host/policy checks pass in the same command.

All ten changed source/test/checker files match the immutable runtime manifest;
see `identities.json`. All seven original PPM identities are retained. The PNGs
are lossless conversions, and captures.png is an inspection contact sheet. Full
pinyin and final captures were viewed at native resolution, with the other phases
also inspected: nihao stays in the native overlay while the document remains caf;
after cancellation and Latin selection, acute composition commits café; clipboard
transfer, shrink and restoration preserve café in both genuine DOM editors.

The two original runs remain failed. No C++ archive or ABI layout changed; no
unsafe site was added. Parent verification is not an independent audit. Chinese
DOM commit/rendering, URL bar, terminal/browser cross-application transfer and the
full original goal remain open. ARM work remains suspended.
