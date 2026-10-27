# ADR0047: Native text scenario through the shared QMP pump

Status: implemented; focused synthetic host verification, pending parent guest acceptance.

## Decision

Add x86-only `run_text_qmp(arch, cmd, timeout, log_path, serial, baseline,
preedit, screenshot)` to the existing synchronous nonblocking QMP pump. Return
`(Completion, Lifecycle, DisplayEvidence, TextEvidence)`, where `TextEvidence`
contains reused `InputEvidence` and `preedit_checked`. Existing input, display
and ordinary QMP wrapper signatures and scenario behavior remain unchanged.
Parent owns module exports, ImageCase, feature/wiring changes, and native editors
using shared Interaction composition and clipboard services.

The complete unique serial lines are, in order:

```text
AluminOS: TEXT ready editors=2
AluminOS: TEXT preedit=acute text=caf
AluminOS: TEXT result source=café destination=café composition=system clipboard=system
AluminOS: DISPLAY ready width=1024 height=768
AluminOS: TEST PASS
```

Only complete lines authorize progress. Reject failures, malformed, duplicate,
reordered or premature markers. Start with a checked baseline before input.
Send one command at a time, match its QMP id and wait the existing 50 ms after
acknowledgement before progressing. Commands 0–12 click source at (160,180),
type `caf`, and press/release Alt+apostrophe. At 13 acknowledged commands, wait
for the preedit marker and check the preedit capture before sending `e`.
Commands 13–27 commit `é`, Ctrl+A/C, click destination at **(700,310)**,
and Ctrl+V. The destination coordinate is outside the raised source's bounds;
(500,310) would focus the source again. Qcodes are `alt`, `apostrophe`, `ctrl`.
Absolute screen positions map to QMP's 0..32767 endpoint-inclusive axes.

Capture final only after all 28 ACKs and the result/display/pass markers.
All three artifact paths must differ; remove any existing file before requesting
the corresponding dump. Each dump needs a matching ACK and a successful bounded
checker invocation. Failed text screenshots abort rather than retrying into a
different phase. Only then request host quit. Classification additionally
requires exit 0, no timeout or rejected lifecycle event, one `host-qmp-quit`
shutdown and acknowledged host quit. One pump owns all socket reads and events.

## Pixel evidence and its limits

The strict shared P6 parser requires an entire 1024×768 RGB8 raster. Baseline
checks every pixel, including empty bodies and absent cursor/caret. Later phases
check exact background, window bounds, titles, stacking and 7×11 white cursor
outside bounded first-line text regions, with the cursor checked even when it
intersects a text region. Source rises during preedit; destination rises finally.
Window/body geometry and palette follow the frozen native scene. Text regions
begin at body Image origins (96,148) and (448,276), bounded to 180×64 pixels.
Within them require actual foreground (20,24,32) ink, a blue preedit decoration,
source selection (164,193,235), and a solid two-pixel-wide black destination
caret. Baseline, preedit and final have different required evidence.

This is **not a whole-glyph raster oracle**: it does not independently rasterize
DejaVu or prove that foreground shapes spell `café`. The production contract uses
real DejaVu through fontdue 0.9.5 at size 24; exact document content comes from
serial markers emitted by the actual editors. Parent must inspect all three
actual guest PPMs. Synthetic mock rasters only exercise the harness and must
never be published as guest captures or reference glyph goldens.

## Verification

Focused Rust integration tests cover strict markers/classification, a mock QMP
peer checking all 28 events and capture barriers, missing/rejected ACKs,
premature/duplicate markers, stale preedit pixels, and missing quit ACK.
Checker mutation tests reject wrong geometry, cursor, blank text, missing ink,
selection, underline and caret. A deliberate wrong-apostrophe-qcode mutation
fails the mock test before the green run. Existing input/display tests protect
shared-pump compatibility. Tests run only on Spark 3 with at most eight build
jobs in an isolated directory. No QEMU run, ARM build, local build/test, or guest
acceptance claim belongs to this implementation step.
