# Native browser returning quit — source review R2, 2026-10-27

**Disposition: prior B1 is closed at the source/adapter-contract level. No new consequential blocker found in this narrow review. This is not browser runtime acceptance.** Ordinary quit now preserves the caller's return path; interrupted Web `spin_until` remains an explicitly unsupported terminal boundary.

Scope: ADR0065, `personality/browser-runtime`, the applied `CoreLoop.cpp`, `EventLoop.cpp` and `browser-v1.h`, browser-entry's pump, `BROWSER-NATIVE.md`, `toolchains/cxx/browser-quit` and saved quit evidence. Read-only source, hash, inventory and saved-disassembly inspection; no builds, tests, VMs, ARM work or delegated agents. Only this audit was written. Ongoing libc capability/VM implementation was not reviewed. The pinned upstream Core/EventLoop and Web/EventLoopPluginSerenity source was also read directly from the existing Spark2 native-source tree, without executing the browser.

## B1 closure and the remaining terminal boundary

`personality/browser-runtime/src/lib.rs:150` now sets permanent queue quit, notifies, and returns. `NativeServices` has no `exit_owner`. No capture callback is invoked by `request_quit` or the owner-only query. `dispatch_one` (`:192`) returns after quit, including recursive dispatch from an active callback. This removes both earlier ordinary-quit stack abandonment and the earlier fatal recursive-pump path.

`personality/libc/browser/EventLoop.cpp:97` first calls `Core::EventLoop::current().quit(0)`, then requests component queue quit. The actual pinned upstream `Core::EventLoop::quit` cancels pending jobs before forwarding the exit request. Its `exec` retains an `EventLoopPusher` local whose destructor is now reachable on normal return. Native `CoreLoop.cpp:15` observes local/component exit, retires pre-existing component quit via dispatch, and returns `m_code`. Its pump checks exit before waiting and before processing another Core batch. Local Core quit remains a local exit plus wake, not permanent component shutdown.

The browser-entry pump (`personality/libc/browser-entry/entry.cpp:98`) returns existing status `STATE` (2) after observing component quit. A positive-count call dispatches once even when quit was already set, permitting retirement while a view exists. A zero-count call only queries; after view close the entry pump returns early, so final retirement must use the direct owner dispatch API. `entry.h` and `BROWSER-NATIVE.md` make the parent's final dispatch responsibility explicit. Ordinary return leaves the caller able to close its view, release roots and arrange VM/thread cleanup; these operations are not performed by queue quit itself.

`EventLoop.cpp:77` tests Core/component exit before calling the Web predicate and reaches `VERIFY_NOT_REACHED` on interruption. Saved x86 disassembly shows the checks preceding the predicate and branching to `ak_verification_failed`. The nearest upstream adapter similarly checks quit before the predicate but calls `::exit(0)`. The native fatal boundary is explicit, not equivalent to upstream successful process exit and not graceful nested teardown. A suspended callback/capture may be abandoned there. That disclosed special case does not reopen B1's ordinary-quit defect or justify an owner-exit hook in the ordinary dispatcher.

## ABI, ownership and reentrancy

The C declaration `uint32_t aluminos_browser_v1_quit_requested(void)` matches the Rust `extern "C" -> u32` export, which converts the checked owner query to exactly 0 or 1. Existing signatures and the capture/run/destroy C layout are unchanged. All seven queue/owner symbols appear in the final unresolved inventory and correspond to the runtime macro; network and presentation remain separate imports. No IPC, protocol or native POSIX mechanism was introduced by this correction.

The shutdown drain (`src/lib.rs:172`) starts only at dispatch depth zero and holds depth one throughout retirement. Entries leave the queue before foreign callbacks; no state borrow or scheduler mask spans run/destroy. A nested post-quit dispatch returns without recursively draining beneath an active run or destructor. The active capture's destroy runs before depth falls and before unrun captures are drained. A destructor may enqueue more owned work; the outer drain then destroys it without running it. Capacity remains charged through destruction, and cancelled captures retain ownership until owner retirement. No new double destruction or producer-side destruction path was found.

These guarantees concern runtime-owned captures and returning callbacks. Quit does not preempt an already executing Core event batch or browser callback. Fatal invariant failures and the named Web spin boundary do not guarantee retirement. The unchanged unsafe backend obligations still require authentic sole-CPU cooperative context/owner checks, prior-mask restoration and atomic compare-before-park/notify behavior; the host backend is not proof of those native properties.

Post-quit producers can still transfer captures. Therefore an initial drain is not proof of quiescence: the caller must stop/join producers and perform final owner retirement while callback dependencies remain alive. Teardown that itself creates captures must also precede that final retirement. A recursive dispatch made inside an active callback is not a final drain. Queue activation is immortal and cannot be restarted. These are explicit lifecycle constraints, not newly discovered blockers; no concrete integrated shutdown driver is established by this evidence.

## Saved evidence and provenance

- All seven `browser-runtime/evidence/tested.sha256` entries match current files. Saved green output records one queue unit test and nine owner integration tests passing, plus a successful x86 freestanding library compile. The source cases cover ordinary caller RAII, nested quit returning through both dispatches, deferred retirement, shutdown-destructor reentry and a joined late producer followed by final drain.
- Saved negative evidence rejects terminal ordinary quit with exit 73 and omitted retirement with an assertion failure/exit 101. Existing cancellation/deadline mutations also fail. None was rerun here. Tests invoke Runtime methods; the seven C exports are instantiated for compilation, not exercised by a linked C++ browser consumer.
- All three applied shared C++/header files match `browser-quit/sources.lock.json` after-hashes. Both locally saved replacement object files match `evidence/artifacts.json`. The browser-entry source/header/build recipe/linker script match its saved input hashes, and all six `quit-integration.lock.json` pins match. This ties the reviewed sources to the saved compile/link records without claiming fresh execution.
- Saved rebuild/preservation evidence records only `CoreLoop.cpp.o` and `EventLoop.cpp.o` changed. Original LibWebView SHA256 is `1c4d88c4e3651bee626c3161c23b6746672a3ed8b101502de9e627c981bdcac6`; replacement is `e53e29a6b97dea7e1a54d1480c7642a5c9a76d9fa153c1c3f23356e46a0676d1`. The archive preservation statement is saved evidence, not a fresh remote archive comparison by this review. Saved object symbol inventories contain the new query and no `exit`, `_exit`, `quick_exit` or `pthread_exit` import. Core exec disassembly has a normal return after optional retirement; Web quit forwards to the returning request export.
- Independently comparing saved native-memory and quit unresolved lists confirms **98 → 99**, with only `aluminos_browser_v1_quit_requested` added and none removed. The 99 are seven queue/owner, three network/presentation, 88 `aluminos_libc_v1_*`, and `aluminos_libc_executable_path`. The saved strict `--no-undefined --gc-sections` link remains red (exit 1); it selects the replacement LibWebView and native-memory LibCore. No linked native backend or actual browser execution is demonstrated.

ADR0065 and the runtime README retain historical wording that the C++ patch is only proposed/not applied. The applied shared sources, pinned rebuild evidence and newer browser handoff/quit README supersede that phase description. This documentation lag is not an additional source blocker and was not edited here.

## Exact updated unsafe-token ceilings

Counted using only the repository `scripts/arch-check.py` comment/string masking function, without running its policy checks or tests. Counts include unsafe attributes, declarations, blocks and tests; macro tokens are counted at definition, not again at expansion.

| File | Exact ceiling |
| --- | ---: |
| `personality/browser-runtime/src/lib.rs` | 13 |
| `personality/browser-runtime/src/exports.rs` | 11 |
| `personality/browser-runtime/src/queue.rs` | 0 |
| `personality/browser-runtime/tests/owner.rs` | 29 |
| **Total** | **53** |

Compared with R1: exports increase by one for the seventh unsafe no-mangle attribute; tests increase by six; lib/queue are unchanged. The export file has seven unsafe attributes, two unsafe function declarations and two unsafe blocks. No browser-runtime entries currently exist in `unsafe_budget.toml`; these exact ceilings have no reserve and the budget file was not changed. They approve neither a future backend nor browser runtime acceptance.
