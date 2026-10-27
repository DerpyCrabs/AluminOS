# x86 native browser input source review — round 2 — 2026-10-27

**Disposition: source approved for the focused rejection correction. The sole P1 from round 1 is closed. No new consequential source blocker was found in this delta. This is not guest input acceptance.**

Scope: independently inspect the correction in `kernel/src/browser_input.rs` and `kernel/src/browser_owner.rs`, its production-classifier tests, and retained Spark2 evidence against [round 1](2026-10-27-browser-native-input-source.md). The earlier ownership, six-export binding, actual Host/context checks, stack accounting and combined genuine Interaction/Visible/timer derivative conclusions remain bounded by that review. No builds, tests, VM runs, agents or commits were performed. Only this audit was written. The root's separate nonaccepting diagnostic harness is outside scope.

## Rejection correction

- `browser_input::disposition` is safe production code, outside the test-excluded native module. Status 0 yields `Completed`; 1 (stale session), 4 (clipboard unset) and 13 (edit rejected) yield `Rejected(status)`; 12 yields `Busy`; all other final statuses remain `Err`.
- Native `dispatch` applies this classifier after the genuine foreign call. Its only Interaction-to-legacy key fallback remains statuses 10/11/14. Rejection statuses do not take that branch, so cancelled or partially processed operations are not replayed through legacy insertion.
- `BrowserOwner::service_input` pops the front command once for either Completed or Rejected. Rejected emits `input rejected status=…`; `native_failure` is diagnostic-only and does not terminate. Busy does not pop. An unexpected error still logs and calls the fatal hook. Rejection is not represented as successful DOM mutation.
- Overlay synchronization follows the dispatch match, including rejection and Busy. The next pump can process the next queued command after rejection; no rejection retry or queue drain was introduced.

The genuine C++ paths support this distinction: unset paste propagates the system clipboard status through `apply`; empty history and cancelled `beforeinput` return edit rejection; session/focus checks can reject an obsolete edit. `apply` retains its batch-release guard on early returns. Retrying these outcomes would be unsafe because earlier work in the same operation can already have occurred. The correction consumes them without weakening C++ mutation checks.

## Preserved contracts

The copied scalar front command is dispatched after the NativeSeat borrow and IRQ mask end. Queue removal uses a fresh, short mask; the rejection diagnostic runs after that mask ends. No new foreign call, allocation owner or release was introduced. Snapshot copying still occurs while the frontend-owned text is live, and its callback still executes once after native borrows/masks end, including normally returned error paths. Snapshot errors retain their separate policy; this correction does not broadly suppress overlay or ABI failures.

Real owner/context authentication, persistent system Interaction and six-export installation, FIFO command handling, pointer routing, scalar-zero legacy keys, and the owned preedit overlay are preserved. No C++/Host/mapping changes are part of this correction. The earlier finite limits and static stack analysis are carried forward, not re-established as runtime high-water measurements.

Independently counted `unsafe` tokens using only `scripts/arch-check.py::code_only`, without running the policy scanner: input **5**, owner **11**, services **10**, guest **39**, main **33**, Interaction bridge **21**, tests **0**. These match round 1. Policy registration remains a separate existing obligation: the inspected `unsafe_budget.toml` still lists owner as 10.

## Evidence and limits

Read retained Spark2 `/tmp/aluminos-browser-interaction-live-01` evidence:

- `rejection-red.log` records the focused mutation failing with `Err(1)` versus `Ok(Rejected(1))`. It stops at the first rejection assertion; it is not three independent runtime rejection reproductions.
- `rejection-green.log` records all five focused tests passing. The new test directly exercises production classification for 1/4/13, a subsequent 0, Busy 12, and fatal classification for 3/15. Its queue pop is test code; actual owner consumption, no fallback and continued guest operation are not executed by this test. Owner behavior above is established by source inspection.
- `rejection-link.log` records successful optimized release linking; `rejection-layout.log` records page-aligned sections and full LOAD coverage of the recorded x86 build output. These are saved results, not reruns or input-runtime evidence.

Independently hashed the retained corrected `interaction-rejection-kernel.elf`:

`a1c9dea4035ed2a20e0753a716c48d63112e1e1e8ef7bc6f3d225f5ac46c5a3d`.

The three entries in `tests/browser-input/evidence/rejection-source.sha256` match current local files. Independently compared local and Spark2 hashes for those three sources, NativeView.cpp/.h, the Interaction bridge, browser services, browser guest and main: all match. Corrected input SHA-256 is `1125e4aa5f5b220cb8d048d3cb7d7d9bc098093999af01a12319544f97fb4635`; owner is `1227bc0a79ffb57a8f06767879ce8eb1932fb976abfe6a0ae1d40845151f804a`.

Actual fresh-clipboard paste, empty undo, real cancelled `beforeinput`, subsequent successful editing without duplication/termination, IME café/preedit, clipboard, focus/navigation and final scanout remain guest gates. The prior failed rendered-page diagnostic is not upgraded by this source approval or by the corrected ELF hash. No guest or whole-goal acceptance is claimed.
