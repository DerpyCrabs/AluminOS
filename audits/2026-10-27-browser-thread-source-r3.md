# Native personality threads — independent source review, round 3

Date: 2026-10-27. **The remaining R2 P1 is closed at source level. No new blocking finding in the narrow scheduler correction.** This is not guest acceptance or approval of browser activation; that work remains under separate review.

Reviewed R1 `2026-10-27-browser-vm-thread-source.md`, R2 `2026-10-27-browser-thread-source-r2.md`, ADR0073, actual scheduler/adapter/mapping/TLS source, and saved `tests/personality-threads/evidence/r2-capacity` evidence. Scope: exact capacity-failure fix, capture lifetimes, adjacent failure ordering and compatibility with the accepted VM/stack contracts. No broad hardening, builds, tests, VM runs, implementation edits, agents or commits. Only this audit file was written. Hash calculations and source-token counting are read-only inspection, not rerunning evidence.

## Why the R2 P1 is closed

`kernel/scheduler/src/lib.rs:308` now stages `(stack, tls, task)` in a local `Option` outside `locked`. The closure calls `owners.take()` at line 315, so it captures a mutable borrow of the Option, not ownership of its payload. Capacity lookup returns `Error::Capacity` at line 314 before the take. Dropping the invoked closure therefore cannot destroy those owners.

`locked` finishes its Core access, drops `Enter`, then restores its local IRQ mask (`:269–274`) before returning. Only afterwards does the outer `spawn_prepared` scope destroy the still-populated Option. The tail-expression form does not transfer the local into the closure or extend the callee's guards into this destruction. Thus the rejected stack's admission callback can call `current_id()` without overlapping exclusive Core access or tripping the reentry guard.

The production caller holds its own `Mask` across `with_record` and the entire `spawn_prepared` invocation (`kernel/src/personality_threads.rs:204–219`). That outer mask survives the scheduler's nested mask restoration and rejected-owner destruction. The scheduler's existing caller allocation/drop obligations remain necessary and unchanged; the fix does not promise to supply an outer allocation mask to arbitrary callers.

`with_record` has released the records borrow before invoking the spawn closure (`:109–117`). The removed record belongs to an unstarted target, not the executing creator. Consequently `OwnedStack::drop` (`:42–48`) can authenticate the creator through `mapping_stack`/`current_stack`, read real RSP, then mask and unmap. RetainedTls is only a view; its destruction does not reclaim the registry's actual TLS Owner. Capacity failure restores a consumed, unstarted record to finite quarantine, returns `Error::Exhausted`, and never publishes/registers a child. This is an honest failed Clone, not retryable capacity reservation.

## Other failure and success ordering

- Wrong-scheduler PreparedThread and invalid stack bounds return before `locked` (`scheduler/src/lib.rs:298–304`). Their transferred arguments are destroyed outside Core/Enter, still within the production caller's mask. `spawn` identity exhaustion likewise occurs before acquiring Core. These paths do not acquire the problematic capture lifetime.
- After a free slot is found, the closure takes owners exactly once. There is no further recoverable `Result` error before publication: the retained TLS view returns a scalar, x86 Context initialization uses already-validated bounds, and Box allocation follows the existing terminal allocation/panic contract. This correction does not make unwinding or fallible post-take rollback safe; neither is supported by the existing non-unwinding kernel boundary. Success leaves the outer Option empty and transfers stack/TLS/task into the same ready slot without inline dispatch.
- The nearest existing ownership pattern, `try_join` (`:346–368`), removes the exited slot under `locked`, then destroys it outside Core under a mask. The new capacity path follows that separation. Adapter reap and quiescent cleanup still release registry borrows before disposal; allocation and replacement-stack errors still clean up under their caller masks.
- Adapter and mapping-helper hashes are unchanged from R2. Immediate terminal handling of map/unmap failure still prevents poisoned-Host mask destruction; the fatal hook must remain Host-free, non-scheduling and non-unwinding. Authentic executing-stack admission still requires an owned usable range of at least 1 MiB and at least 768 KiB below actual RSP, including every stack drop. No dispatcher range or admission bypass was introduced.

The inspected parent callback (`kernel/src/browser_guest.rs:165–184`) returns `None` for dispatcher identity, authenticates initial identity/FS/retained ownership, and otherwise queries child ownership. Its VM admission reads actual RSP and checks the same remaining allowance. The pump loop calls reap on the initial browser-owned stack (`:310–312`). This is compatible with the reviewed contract, not a review of the rest of activation, termination or shutdown. The allowance remains conservative policy, not a measured whole-call stack maximum.

## Saved evidence and provenance

All eight entries in `r2-capacity/tested.sha256` and all four entries in `r2-capacity/scheduler-tested.sha256` match current files. The scheduler, scheduler tests and both verification scripts are bound by these manifests. Adapter, thread runtime, mapping helper, TLS and personality backend retain the R2 reviewed identities.

Inspected `verify-r2.py` without executing it. Its red mutation removes only outer staging and the take, recreating owner capture by value. Saved `red.log` fails the focused regression with `scheduler reentry` at the actual scheduler guard. Saved `green.log` reports all ten scheduler model tests passing. The focused test (`kernel/scheduler/src/tests.rs:270–315`) fills capacity, rejects a prepared spawn, invokes actual `current_id()` from rejected Stack Drop, checks caller masking, single destruction and preservation of the occupied slot. It executes production spawn/lock/drop code with model context and Host; it does not execute native mapping, FS installation or a context switch. The older owner-disposal test complements it. Source inspection establishes the production callback connection.

Saved x86 check/object logs finish successfully. Symbols contain all six defined thread exports and an unresolved genuine `aluminos_libc_thread_enter_v1`. The fixture compiles actual native adapter dependencies while disabling archive discovery in its disposable copy; it is not a final C++ link or evidence of guest pthread behavior. No saved command was rerun for this review. Final linked helper closure, actual x86 create/exit/join, component-wide termination and browser activation remain separate acceptance gates.

## Exact unsafe ceilings and source identities

Independently counted using only `scripts/arch-check.py`'s `code_only` function and `\bunsafe\b`, masking comments/literals and counting repeated tokens separately. Counts and token lines match the saved `unsafe-counts.txt` exactly. These are snapshot ceilings; budget-file updates remain parent-owned.

| File | Exact tokens | Current budget |
| --- | ---: | ---: |
| `kernel/scheduler/src/lib.rs` | 22, unchanged | 22 |
| `kernel/scheduler/src/tests.rs` | 16 | 13 |
| `kernel/src/personality_threads.rs` | 22 | missing |
| `personality/libc/thread-runtime/src/lib.rs` | 20 | missing |
| `personality/libc/thread-runtime/src/mapping.rs` | 0 | missing |
| `arch/x86_64/personality_tls.rs` | 7 | 5 |
| `tests/personality-threads/src/lib.rs` | 0 | missing |

Reviewed SHA-256 identities (file digests, not commit IDs):

```text
fdad6f60d4e195bf9ceedaad85387b61a08d9acdba4dd770eefff4af8758f132  kernel/scheduler/src/lib.rs
dd1d7a2be5cb9b7974778df493cf8bd35b25f8db0be35aef38e08f837c80491a  kernel/scheduler/src/tests.rs
d4920db97f42869cfeb760d85eab6395d8f66791d169856ca406ebd80647dcdb  kernel/src/personality_threads.rs
1a2e558d837b914564a3adb0c729876b3c80e1de48f766128a0dd4b4a0ad9a70  personality/libc/thread-runtime/src/lib.rs
4c46abf792ec304b0f0c597f0cc750dd5dc4ce0093a218ca3b6dbaa1283c7918  personality/libc/thread-runtime/src/mapping.rs
7cb2f97a2ee386cb95e11f61f061e18308d58ff493023d80bc03e1b2196593d3  arch/x86_64/personality_tls.rs
85a4e6cd2f7df21f994132e33a40374e47a7d4a0613b8395a1a3bb9c9528222c  kernel/src/personality_backend.rs
fa5f86336a5e2d81521d0b3794c2a5feaa6b521c4a66ababea801233ace158d4  tests/personality-threads/src/lib.rs
37e86d181e69a5a671a79455b6e24f4f2be1ad158ae2fab74e609ea030bd865b  tests/personality-threads/verify-spark.py
a0ea7f8ca315d3185a5c02672ea250c384e75c9f0a4ea3ff8f747033f762e89e  tests/personality-threads/verify-r2.py
```
