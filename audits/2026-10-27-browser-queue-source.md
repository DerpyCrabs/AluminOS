# Native browser owner queue source review — 2026-10-27

Scope: `personality/browser-runtime`, ADR0065, the native C++ adapters, `browser-v1.h`, and `BROWSER-NATIVE.md`. Source/evidence review only: no builds, tests, VMs, delegated agents, or implementation changes. Saved Spark3 evidence was read, not rerun. The closest upstream adapter and callers were also read directly from Spark2's existing `~/Projects/AluminOS-cxx-entry/native-source/ladybird` tree (the pinned source identified by BROWSER-NATIVE.md).

**Disposition: one integration blocker.** The queue's normal ownership and synchronization paths are consistent with the stated cooperative backend contract, but the terminal quit policy is not a compatible replacement for ordinary C++ event-loop quit. Do not freeze the advertised parent-facing quit/exit API as accepted on this evidence.

## B1 — High: ordinary quit terminates the owner before the C++ caller can finish its lifecycle

Locations: `personality/browser-runtime/src/lib.rs:151-177,179-214`; `adr/0065-native-browser-owner-queue.md:58-77`; `personality/libc/browser/EventLoop.cpp:87`; `personality/libc/browser/CoreLoop.cpp:15-23`.

`request_quit()` immediately drains and calls nonreturning `exit_owner()` when dispatch depth is zero. When called from a dispatched callback, the outermost `dispatch_one()` drains and exits instead of returning to its C++ caller. This is mandatory behavior, not a choice a future Backend can correct: the trait requires `exit_owner() -> !`, with no resumption of the engine.

The closest real adapter does **not** give ordinary quit these semantics:

- Upstream `Libraries/LibWeb/Platform/EventLoopPluginSerenity.cpp:38-40` implements Web plugin `quit()` as `Core::EventLoop::current().quit(0)`.
- Upstream `Libraries/LibCore/EventLoop.cpp:74-78` first cancels pending jobs and requests implementation exit. Its `exec()` (`:97-101`) returns through its local `EventLoopPusher` destructor. `EventLoopImplementationUnix.cpp:295-303,311-315` implements quit by setting the exit flag/code, then returns that code from `exec()`.
- The repository's native `CoreLoop::exec()` likewise returns `m_code` after `m_exit`; its `quit()` sets that local flag and queues a wake. Native Web `EventLoop::quit()` instead delegates directly to the new runtime, without requesting this Core exit or cancelling Core pending jobs.
- A concrete upstream caller is `Services/WebContent/ConnectionFromClient.cpp:71-74` (`die()` calls Web plugin quit), with `Services/WebContent/main.cpp:218-230` returning `event_loop.exec()`. Ordinary quit allows that scope's owned client and other locals to leave normally. This is a caller-contract reference, not a claim that the IPC WebContent executable is the native component.

There **is** an explicit terminal special case in the closest adapter: `EventLoopPluginSerenity::spin_until()` (`:17-23`) checks `was_exit_requested()` and calls `::exit(0)` while spinning. It is therefore incorrect both to assume all nested spins gracefully return and to extrapolate this special case into terminal behavior for every ordinary quit. ADR0065 correctly notices that the current native Web spin has only a predicate and void pump, but that limitation does not justify changing the ordinary caller lifecycle.

Consequential native sequence: C++ holds the engine/view root, pumps or executes the event loop, then performs owner-side teardown after the loop returns. A callback requests Web quit. Rust destroys queued captures and permanently exits at the end of that pump; the C++ caller never regains control. At depth zero, even the statement after `quit()` is unreachable. Destroying queued captures is not destruction of the caller's stack roots or component state. `BROWSER-NATIVE.md` explicitly assigns the view root lifetime to the caller and describes `NativeView::close()` as the teardown operation; `NativeView.cpp:38-49` destroys the traversable and clears retained state. Neither `request_quit()` nor `finish_quit()` performs that lifecycle, and a non-unwinding owner exit cannot run the suspended C++ stack destructors. No concrete native driver exists here to establish that all such cleanup has already occurred.

The nested policy also has a precise limit: if an active callback requests quit and subsequently needs another `dispatch_one()` before returning, the entry check calls `fatal()` immediately. That abandons the active capture before its `destroy` callback and may leave queued captures unretired. ADR0065 discloses fatal reentry, but its statement that active callbacks finish and every unrun capture is retired applies only when callbacks return without further pumping. The saved quit test exercises that returning case only.

Required resolution before integration: agree the C++ quit/lifecycle contract and coordinate ordinary loop exit with caller-controlled owner cleanup; keep terminal owner termination as an explicitly separate lifecycle decision. Reconcile native Web nested-spin behavior and ADR0065 with that decision. Do not substitute repeated empty dispatch returns or unwinding through the C ABI. Merely supplying an `exit_owner` implementation cannot repair this mismatch.

## Reviewed paths without an additional source blocker

- **Capture ownership and owner-only destruction.** `BrowserTask` has the C capture/run/destroy layout with nullable callback representation; invalid callbacks terminate before invocation. `Capture` has no destructor. Enqueue transfers the triple without invoking foreign code; a queue entry is removed before `run`, followed by exactly one `destroy` on the asserted owner. Cancellation marks an entry for owner retirement, does not destroy inline, and cannot find a token already removed for an active callback. Repeated/unknown/zero cancellation is harmless. This matches `OwnedTask.h` and the timer adapters' handling of consumed tokens. Web timer generations protect stop/restart against a stale cancelled capture; Core timers hold their own referenced timer object and clear the dispatched token before the callback.
- **Bounds and rejection.** `owned` includes queued, running, nested, and currently destroying captures; capacity is released only after destroy returns. It therefore cannot be evaded by recursive dispatch. Full capacity, invalid context/callbacks, arithmetic exhaustion, and activation misuse are terminal paths, not recoverable failed transfers. Exactly-once retirement is established for successful paths, not for process/component termination on fatal rejection. The ADR states that distinction; it must not be described as graceful rejection.
- **Concurrent cooperative producers.** Enqueue requires authentic current context but deliberately does not require owner identity. State mutation is bounded and masked against scheduling, matching the sole-CPU cooperative contract. Producers never access the adopted capture again, and only the owner invokes its callbacks. The atomic busy flag is an exclusive-borrow check, not a general SMP queue lock; no SMP support is inferred. There is no producer-side foreign destruction on rejection.
- **Borrow/mask lifetime and nesting.** `state()` releases its exclusive borrow and busy guard before restoring the prior mask. Removed entries leave state before callback invocation. Run, destroy, poll, and wait occur without a live state borrow or mask. Destructors can enqueue/cancel/nest dispatch before quit. Nested cancellation retires the cancelled entry without running it. The quit exception is B1, not a general callback-borrow failure.
- **Memory ordering and wake handshake.** Busy acquisition/release uses Acquire/Release; publication uses Release compare-exchange and Acquire load, with immortal storage and no reset. Queue mutation precedes Release epoch increment and notify. Dispatch reads the epoch with Acquire before inspecting queue/deadline; a producer after that observation changes the value checked atomically before parking. A producer before the observation is visible to the subsequent synchronized state read. Correct compare/register-park versus notify and deadline wake remains an explicit unsafe Backend obligation; no lost-wake source defect was found under that obligation.
- **Authentic context hooks.** Runtime construction, installation, dispatch, delayed scheduling, cancellation, and quit check owner/context as appropriate. The unsafe trait requires actual engine identity, the correct cooperative CPU/context outside interrupts, non-reentrant short hooks, and prior-mask restoration. These are requirements, not implemented native checks: the only Backend here is the host fixture, whose owner uses `ThreadId` and whose context flag is synthetic. A concrete Backend must still substantiate those properties. Its absence is the stated milestone boundary, not an invented implementation defect.

## Saved evidence and its limits

All seven entries in `personality/browser-runtime/evidence/tested.sha256` match the current files: Cargo manifest/lock, three Rust source files, `tests/owner.rs`, and the verification script. This was a read-only hash comparison. ADR/README/C++ sources are not covered by that manifest.

`commands.json` and the logs record cancellation and deadline mutations failing with assertion failures (exit 101), followed by one queue unit test and five owner integration tests passing, and an x86_64-unknown-none release library compile succeeding. The saved host cases cover producer transfer/blocking wake, elapsed delay, nested run/destructor reentry, deferred cancellation, capacity including active captures, terminal context/owner failures, duplicate activation, and the returning-callback quit drain. The quit fixture asserts process exit 74 and a capture log; it encodes the new terminal policy rather than validating compatibility with a C++ lifecycle.

The six exports are macro-instantiated in the host test module for compilation only; the tests exercise Runtime methods, not a linked native C++ consumer through those exports. Freestanding library compilation does not instantiate a concrete native Backend. There is no linked browser/guest acceptance, native context/park validation, or whole-goal completion claim in this review.

## Exact unsafe-token ceilings

Counted with the repository `scripts/arch-check.py` comment/string masking function, without running its policy checks or any tests. Counts include `unsafe` attributes, declarations, blocks, and tests; macro tokens are counted in their source file, not expanded again at use sites.

| File | Exact observed ceiling |
| --- | ---: |
| `personality/browser-runtime/src/lib.rs` | 13 |
| `personality/browser-runtime/src/exports.rs` | 10 |
| `personality/browser-runtime/src/queue.rs` | 0 |
| `personality/browser-runtime/tests/owner.rs` | 23 |
| **Total** | **46** |

These files currently have no entries in `unsafe_budget.toml`. The numbers provide exact per-file ceilings for the reviewed snapshot, with no reserve; they do not waive B1 or approve a future Backend. The export count includes six `#[unsafe(no_mangle)]` attributes, two unsafe function declarations, and two unsafe blocks. No budget file was changed.

Queue identifiers are a separate bound: tokens range from 1 through `u64::MAX` (18,446,744,073,709,551,615), never reuse, and immediate tasks consume IDs too. The next enqueue after issuing the maximum token is terminal. Epoch exhaustion is independently terminal and can occur earlier because cancellation and quit also increment it.
