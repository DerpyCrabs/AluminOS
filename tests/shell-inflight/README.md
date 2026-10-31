Finite input/output resize regression
=====================================

Build the explicit ARM BrowserGpu shell input profile with
`ALUMINOS_SHELL=1 ALUMINOS_SHELL_INPUT=1` and the original pinned candidate,
compiler database and normal EffectWeb assets. Immediately run:

```
python3 -B scripts/test-shell-inflight.py <fresh-boot-directory> artifacts/shell/<unique-run>
python3 -B -m unittest discover -s tests/shell-inflight
```

The executable uses actual QMP keys and VNC mode changes on ARM/KVM. It verifies
browser3 key adoption -> output mode -> exactly one successful ACK -> actual
public Page viewport, retained browser/shell pixels and a painted single `b`.
The existing diagnostic beforeinput workload is bounded to 40ms; its added
marker reports exactly one input commit. It adds no timer or checkpoint.
A real shell2 address key must then overlap resize-Busy, followed by its ACK,
accepted viewport and the consumed painted `a` glyph. Four physical attempts
are the maximum; lack of overlap fails. Fresh pinned VARS, clock, fixture,
executed helper, oracle, glyph inputs, serial and QMP are retained.

Spark2 `AluminOS-shell-ec5c1a1b` result `artifacts/shell/inflight90` passed both
phases and clean QMP quit. Its image is under
`target/xtask/logs/run-1793427600433551906-212171/`; `source-match.json` authenticates
12 runtime/fixture files and the executed helper/oracle. The final stricter
boundary/duplicate oracle also replays this capture successfully. Both characters
and resized chrome were visually inspected. Actual pre-edit address rejects the
glyph classifier. Three ARM tests pass; four classifier mutations fail under
`artifacts/shell/inflight93-controls`.

Matched `artifacts/shell/inflight91b` changes only NativeBridge.cpp: advancing
`last_revision` when resize returns Busy drops its retry. The same physical gate
fails `ui-mode-0`: Busy is logged, the key completes, but the actual shell Page
never accepts 800x600. `source-diff.json` authenticates that single source delta.
The earlier firmware-copy failure `inflight91` and overly strict Busy3 waits
`inflight87/88` are retained. Browser3 resize follows the ACK in the real owner
FIFO; this gate does not claim a C++ Busy3 response or manufacture one.

Both default and explicit Browser host checks run these controls. This finite
workload qualifies adopted-key/resize ordering and retry, not ordinary application
readiness, full input coverage, CJK fallback, primary close or the media case.
The complete ARM `cargo +nightly-2026-10-26 xtask host-test --target aarch64`
passed in fresh `CARGO_TARGET_DIR=target/inflight95-host`; transcript is
`artifacts/shell/inflight95-host-test.log`, including these controls, TLS isolation
and bootstrap source policy. Stale-cache compile attempts 93/94 remain retained.
