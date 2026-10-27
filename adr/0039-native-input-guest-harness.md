# ADR0039: x86 native input guest acceptance through one QMP pump

Status: host harness implemented; kernel integration and real x86 guest acceptance pending.

## Decision

Use the existing stopped-start QMP pump for native input acceptance. Keep the
shutdown and display classifiers unchanged. `run_input_qmp(arch, command,
timeout, qmp_log, serial, baseline, final)` rejects non-x86 requests before spawn
and returns `(Completion, Lifecycle, DisplayEvidence, InputEvidence)`. The input
classifier additionally requires x86, ordered unique complete serial markers,
a verified baseline, exactly eight acknowledged input commands, and a verified
final scanout. It delegates clean exit/host-quit acceptance to the existing
display classifier. There is one socket, one outstanding command, and one run
deadline. Unexpected response IDs, duplicate replies, NACKs and truncated QMP
records remain errors. No new guest events are synthesized inside the kernel.

## Frozen guest contract

After native keyboard and pointer queues are ready and the initial desktop is
rendered, emit exactly once, with a completed newline:

```
AluminOS: INPUT ready keyboard=1 pointer=1
```

Initial scene: background RGB `[24,28,38]`; first panel `(96,112,520,360)` with
body `[225,231,240]`; top panel `(448,240,420,300)` with body `[238,241,246]`.
Both title bars are 36 pixels high and RGB `[60,86,140]`, matching `ui/desktop`.
No cursor is drawn until native pointer delivery. The host captures and checks
this baseline through acknowledged QMP `screendump` before sending any input.

The host sends exactly these eight `input-send-event` calls:

1. Absolute point `(500,255)` (x and y in one call).
2. Primary/left button down.
3. Absolute point `(620,335)`.
4. Primary/left button up, in its own call.
5. Qcode `a` down.
6. Qcode `a` up, in its own call.
7. Qcode `b` down.
8. Qcode `b` up, in its own call.

Each absolute coordinate is rounded to QMP's inclusive `0..32767` range using
`round(pixel * 32767 / (extent - 1))`, with extents 1024 and 768. The native
adapter normalizes to `0..65535`; the desktop rounds back to screen coordinates.
Each call must be acknowledged before the next call. A 50 ms bounded pacing
interval follows each ACK. ACKs establish QMP acceptance, not guest consumption:
ordered native queue processing and the guest's final observation establish
actual delivery. There is no additional stage-ACK serial contract.

The guest must consume native button and key transitions in order, including
releases, render the resulting scene to actual scanout, then emit once, in order:

```
AluminOS: INPUT result keys=ab pointer=620,335 window=568,320
AluminOS: DISPLAY ready width=1024 height=768
AluminOS: TEST PASS
```

`keys=ab` attests only raw native key delivery. It makes no IME, text composition,
DOM, browser, or application-input claim. The guest must not derive these values
from expected constants or inject fake input. The parent owns that integration.

## Host evidence

The final `screendump` is checked against every RGB pixel: the second panel is
now `(568,320,420,300)`, the first panel is unchanged, the old location is exposed,
and a white 7×11 cursor is at `(620,335)`, above both panels. The strict existing
P6 parser is reused. Baseline and final have distinct paths; the target file is
removed before every capture so stale artifacts cannot satisfy a new command.
A stale scanout can be retried only within the run deadline. Serial alone never
satisfies acceptance. Only after final evidence does the host request `quit`;
its ACK, one `host-qmp-quit` event, and successful bounded process exit are required.

Mock-peer fixtures verify the literal event payloads and absence of command
pipelining. They cover missing, duplicate, reordered, failed and truncated
markers, premature results, NACK/missing ACK/wrong ID/truncated QMP, failed
baseline, stale final scene, cursor corruption, truncated raster and missing
quit ACK. Synthetic fixture pixels are host-oracle tests, not guest evidence.
Host builds/tests run only on Spark 2/3, at most eight jobs; no ARM guest builds,
VM runs, local builds or QEMU runs are part of this harness work.

## Proposed parent wiring (not applied here)

- `xtask/src/lib.rs`: export `pub mod input;`. Reuse display device arguments for
  the input case on x86: standard VGA plus modern virtio keyboard and tablet.
- `ImageCase` in `xtask/src/memory_probe.rs`: add `Input`, id `input`, feature
  `test-input`, expected Pass, and include it in the explicit case catalog.
  Reject/filter this case for ARM before building or launching it; do not create
  an ARM input matrix entry.
- `xtask/src/main.rs`: use the display resolution/launch-contract setup for Input;
  call `run_input_qmp`, retain all four evidence values, and call `classify_input`
  instead of the shutdown classifier. Preserve existing post-boot checks.
  Save and hash both baseline and final PPMs, and include input evidence in the
  result report. Existing display/shutdown paths retain their current classifiers.
- Kernel/test feature wiring, observed native transitions, real x86 QEMU runs,
  and acceptance artifacts remain parent-owned. No real guest pass is claimed.

## Host fixture verification (2026-10-26)

Spark 3, isolated `/tmp/aluminos-input-harness`, `-j 8`; the copied `lib.rs` had
only the proposed `pub mod input;` export added for compilation. Repository
main/lib/ImageCase files were not edited by this work.

- `cargo test -j 8 -p xtask --test input`: 2 passed, including 17 mock-peer modes.
- Red mutation in the isolated copy: replace normalized x with raw pixel x.
  The mock rejected the first action (`x=500`); the test failed as intended.
  Restore the conversion: both input tests passed again.
- `cargo test -j 8 -p xtask --lib qmp::tests`: 3 passed; real QEMU test ignored.
- `cargo test -j 8 -p xtask --test display display_qmp_retries_scanout_then_quits_and_reaps`:
  1 passed. Other already-passing display tests were not rerun.

No guest acceptance result is inferred from these synthetic fixtures.
