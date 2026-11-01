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
and physical input/clear checks after resume; actual execution is recorded below.
The ARM build13-only debugger path is unchanged.


The single authorized `x86-workspace-preflight20-10` uses reviewed main37b9beb5
and the same image03. QMP pause/read/resume succeeds with complete32-word actual
RSP evidence; both optional RBP data and physical `c`/clear rendered proofs are
retained. Resumed input and cycle10 floating captures were visually inspected.
Seventeen complete cycles pass. Cycle18 secondary tiled input then times out:
its native key completes and selection advances4→5, but the visible values ROI
changes zero pixels because insertion of another `c` leaves the clipped prefix
of a long unbroken `c` string identical. Actual geometry/body proof still passes.
The CPU remains running at `browser_guest::run` (IF1, HLT0), with complete bounded
reads and continued presentations. This is an input-oracle failure, not a fatal
frame or20-cycle acceptance. Raw `input-classification.json`, symbols, stack
reads, serial, QMP, screenshots and the failed run remain preserved.

The prospective `shell_stress.py` correction keeps the physical stimulus finite.
After existing pointer/focus admission it requires that native window's completed
Ctrl+A and the current editor's full selection. Only an observed empty selection
is physically seeded with `c`. It then proves physical clear with fresh zero
selection and rendered values change, captures empty state, types `c`, and requires
fresh native completion/selection plus rendered values change. Select-all alone
may retain the post-focus editor snapshot when `observe_editor` deduplicates an
unchanged empty selection; its target-window key completion must still be fresh.
Clear and typed proofs never reuse earlier snapshots. Existing geometry,
body/overlay and fixture markers remain mandatory; no product, font or ROI changes.
Seven executable controls pass on mind (`workspace-stress-controls04.log`), including
clipped identical prefixes, empty/nonempty cases, missing paint/body, wrong or
historical native ACK and wrong selection. The actual run10 preflight serial also
passes the new parser (`stress-native-parser-audit.json`). Full workspace controls
pass20 tests (`workspace-stress-all05.log`). The first corrected
guest replay is recorded below. Any further replay requires separate authorization.


`x86-workspace-bounded20-11` is the one corrected replay on main e7eefa38,
with unchanged image03/2e4d/assets4607. Preflight and both physical resume proofs
pass; bounded seed/clear/type passes both tiled views. It then fails strictly at
`cycle-1-float1-selected`. Native records show the immediate editor click was
queued against the old secondary Node15 before task activation completed for
primary Node3. Ctrl+A later completes for Node3/editor350 with selection0..1;
the helper correctly rejects that as proof for the captured Node15 pointer.
Actual body and overlay proofs both pass. The CPU stays running (IF1, HLT0,
CR2=0), with complete RSP/RBP reads; no fatal frame was captured. Both the
selected primary and bounded tiled input captures were inspected. No retry or
oracle weakening followed. Raw hashes and parser classification are retained
under this run and `artifacts/platform/task-focus-run11-audit.json`.

The prospective focus barrier follows `scripts/test-shell-modes.py`'s actual
completed ViewFocus path. It binds view identities from observed completed focus
and editor snapshots, rejects ambiguous bindings, and waits for fresh target
activation/current focus plus rendered body/overlay admission before clicking an
editor. Its fresh pointer release must match that target and the focused editor.
All equivalent floating task-click/edit sequences use the barrier, including the
base sequence and every repeated floating action; repeated tiled input also keeps
strict target-pointer checks. No guessed sleep, retry or wrong-window admission
is added. Four queue/parser controls pass; replacing the barrier with the old
click-and-return ordering fails the actual regression (retained red01). Full
workspace controls pass24 tests in `workspace-task-focus-all02.log`. These are
source/host results; another guest run remains pending review.

Run12 passed the actual task-focus barriers, then stopped at the legacy editor
coordinate-cache guard. The correct primary pointer release completed, while
its already-focused editor350/selection0..0 observation was coalesced rather
than emitted again. CPU/presentations continued; no fatal frame was captured.
Raw classification and hashes remain in `artifacts/platform/run12-classification.json`.

The target-aware editor helper now admits that idempotent case using a fresh
completed pointer release for the observed native window, the latest actual
focused editor and current body/overlay proofs. It neither requires changed
metadata nor accepts a historical/wrong-window ACK. The generic legacy editor
helper is unchanged. Thirty combined host controls pass on the parent mind
snapshot (`artifacts/task-idempotent-integrated01.log`), including identical
metadata, stale/wrong-target/current-view and missing-render negatives. Actual
guest qualification and historical fatal05 remain open.

Image14 retains image03's exact Rust/native2e4d/assets4607 inputs and changes only
Embedding's allocation-free theme error diagnostic. Its one authorized20-cycle
mind replay stopped at `cycle-6-restored`: five complete cycles and both cycle6
tiled inputs/native restore bounds passed (140 stages). Reopen was not reached;
there is no theme-error conclusion. The full RSP/RBP reads identify an actual
saved page-fault frame: error3, RIP `ffffffff80231d84`, CS28, RFLAGS10246.
Exact ELF e76005fa disassembly identifies `GC::MarkingVisitor::visit_impl+0x24`,
`movb $1,8(%rsi)`, with RSI `ffffffff802f9f2f` inside InitializeLexicalBinding
code and CR2 exactly RSI+8. The unchanged direct fatal gate does not modify the
stack/registers. Root origin and causal identity with historical05/ARM remain
unproven; no retry or engine change followed. Admitted cycle5 input and timeout
captures were inspected. Raw frames, disassembly, executed helper824df942 and
classification remain on mind in `artifacts/platform/x86-workspace-theme20-14/`.
The initial output-directory setup error occurred before any guest/fixture and
is retained separately as `x86-workspace-theme20-14-setup{,.log}`.

Image15's single authorized replay uses candidate000867, unchanged guest14
sources/assets4607 and executed helper824df942. All20 cycles, six palettes,
final caffeine-light/Escape and secondary retirement pass (457 admitted stages).
Independent offline replay passes160 clear/type phases with actual native key
completion, current target editor selection, changed pixels and body/overlay
proofs (`artifacts/platform/context20-15-input-audit.json`, SHA4f5cd72b).
Cycle20 typed input, default-light and final timeout captures were inspected.

Final reopen fails: view4 startup status5, then retirement proof2. The retained
ThemeLoadDiagnostic reports kind1 (Syscall), is-errno1, code110, negative0,
literal-length4/hash17892686645580689641. Pinned SDK errno110 is ETIMEDOUT;
the literal hash matches `open`, consistent with System::open/openat's syscall
error path. Why it timed out is not established. At timeout QMP is running,
RIPffffffff8007e79b symbolizes Host::now_ns, HLT0/CR2zero, and both32-word
RSP/RBP reads complete. Owned guest/TLS cleanup runs; there is no retry,
full-gate pass, quit0, default promotion or universal/historical fatal closure.
Raw serial, executed modules, captures, stacks and source-reference hashes stay
on mind in `artifacts/platform/x86-workspace-context20-15/`;
`classification.json` SHA9960a328 and timeout SHAe1e7535f describe this failure.
