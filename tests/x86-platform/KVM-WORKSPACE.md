# Opt-in x86 workspace and selector

Owned remote source: `mind:/home/crab/Projects/AluminOS-platform-20261031-d4420fc8`.
Frozen image: `target/platform-image03-selector`, manifest SHA256
`f89ad4a1f126c4866a1d542c1f2f3dbdbc8984642d441b4d92ee985d07fb19b7`.
It uses explicit `presentationhandoff-x86-01@2e4d7def9ae98fc917ede672a3f130f46fa66d6f25bfbe41859c26237783bab9`
and immutable selector assets manifest `4607cb3ddf9872c5f8c17a6703c21fc233045e637e9e764bcb46c2096cf7a401`.
No default candidate or snapshot ABI change. Preparation/object predecessor proofs
are described in `toolchains/cxx/x86-presentation/README.md`.

```sh
python3 -B scripts/test-shell-workspace.py target/platform-image03-selector \
  artifacts/platform/x86-selector-new --target x86_64 \
  --mind-kvm-bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle --server-controls
python3 -B scripts/test-shell-workspace.py target/platform-image03-selector \
  artifacts/platform/x86-appearance-new --target x86_64 \
  --mind-kvm-bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle --appearance-only
python3 -B tests/x86-platform/test_workspace_pixels.py --glyph-capture \
  artifacts/platform/x86-workspace02/caffeine-dark-10.ppm
```

`artifacts/platform/x86-selector04` passes seven stages and quit0: actual native
Connecting, physical invalid HTTP rejection, disconnect, retry and dismissal,
with retained-body/overlay-to-scanout proofs. Rejection and Disconnected captures
were inspected. Positive external feed/Connected remains unqualified.

Server admission uses the current native overlay and three enclosed action-button
borders in the default-dark 1024x768 panel, with ordered gaps and bounded widths.
It accepts the demonstrated disabled Restore border only as a disabled action;
ambiguous, incomplete or extra borders fail. Original fixed-click mismatch01
and disabled-border rejection03 are preserved.

`x86-appearance08` passes all six palettes, final caffeine-light and Escape with
quit0. The initial x86 predicate required near-foreground pixels; failures02,
06/07 and later09 show that literal thresholds depend on the URL glyphs.
They remain preserved. The replacement fixes a coverage model prospectively:
observed RGB must be an expected-background/expected-ink blend with alpha
0.75..1.02 and channel residual<=3. It requires >=24 ink pixels across >=6 columns
and >=3 rows in the same inner-input ROI, with a majority of exact expected
background pixels. The gate also requires the exact palette panel color and fresh
native overlay. Ink alone does not distinguish nearby palette colors.

`audit_workspace_pixels.py` replays all retained expected-panel palette captures
from02/06/07/08/09, covering all six palettes and both short and long URLs. Each
capture rejects blank/old-ink/low-coverage/wrong-hue mutations and an actual
background swap preserving glyph pixels. Raw results are
`artifacts/platform/workspace-alpha-retained01.json`; source and unit controls
are retained alongside it. This replacement is offline-qualified; a new actual
guest replay is pending review. ARM retains its exact original glyph check.

`x86-workspace02` passed physical input/move/resize/maximize/tile/restore and two
extra cycles before the original glyph oracle failed. `x86-workspace05` instead
faulted during cycle2 restore after both bounds were accepted. Its QMP registers
show HLT1/IF0 at `aluminos_x86_fatal` in the exact frozen ELF; CR2 and RSI symbolize
inside `InitializeLexicalBinding::execute_impl`, but CR2 may be stale and the saved
exception frame is still needed. Raw timeout diagnostics, symbolization,
disassembly, serial, QMP and captures are retained. No stability acceptance or
root-cause equivalence with ARM is claimed; this candidate stays opt-in.

`x86-workspace-fault09` passes five repeat cycles without reproducing05, then
fails the old glyph predicate for its longer copied URL. Its timeout records a
running vCPU and successful bounded virtual reads of32 words each at actual RSP
and RBP, in `timeout-diagnostics.json`; those are not a saved fatal frame.
The read-only module rejects malformed/unaligned/noncanonical register values
and retains partial/unreadable memory as diagnostics. Three host controls in
`workspace-fault-controls03.log` cover dispatch, unavailable memory and explicit
stop/read/resume cleanup. `--x86-stack-preflight` adds an opt-in paused snapshot
and physical input/clear checks after resume; its actual guest execution remains
pending review. The ARM build13-only debugger path is unchanged.
