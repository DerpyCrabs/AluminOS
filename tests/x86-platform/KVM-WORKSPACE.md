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
quit0. Thin x86 antialiasing needs a separate glyph check: the same inner-input
ROI requires >=24 pixels within20 per channel of expected ink, >=90% directional
background-to-ink contrast and a majority of exact expected background pixels.
The gate also requires the exact palette panel color and fresh native overlay.
Ink alone does not distinguish nearby palette colors. Retained caffeine-light
has11 pixels within12,24 within16; default-light has11 within16,25 within20.
Original exact-ink failure02 and narrower-threshold failures06/07 remain intact.
Executable controls cover actual-capture blank/old-light mutations, palette
background swaps preserving glyph pixels, missing borders and malformed layouts.
ARM retains its exact original glyph check.

`x86-workspace02` passed physical input/move/resize/maximize/tile/restore and two
extra cycles before the original glyph oracle failed. `x86-workspace05` instead
faulted during cycle2 restore after both bounds were accepted. Its QMP registers
show HLT1/IF0 at `aluminos_x86_fatal` in the exact frozen ELF; CR2 and RSI symbolize
inside `InitializeLexicalBinding::execute_impl`, but CR2 may be stale and the saved
exception frame is still needed. Raw timeout diagnostics, symbolization,
disassembly, serial, QMP and captures are retained. No stability acceptance or
root-cause equivalence with ARM is claimed; this candidate stays opt-in.
