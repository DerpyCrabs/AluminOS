# Native personality threads — independent source review, round 2

Date: 2026-10-27. **Changes required: one P1 remains in spawn-failure cleanup.** The original poisoned-Host return path is corrected; the executing-stack policy and registry-borrow changes are substantially correct, but the new callback exposes scheduler reentry on capacity failure. This is not browser activation or guest acceptance.

Reviewed actual `kernel/src/personality_threads.rs`, `personality/libc/thread-runtime/src/{lib,mapping}.rs`, ADR0073, saved `tests/personality-threads/evidence/p1-fix`, and the directly relevant scheduler/Host/TLS implementation. Read the parent's mapping callback only to confirm the reachable callback chain. No builds, tests, VM execution, implementation edits, agents or commits. Only this audit file is owned by this review. Hashing and masked source-token counting are inspection, not test execution.

## P1 — scheduler-capacity cleanup invokes mapping admission under the scheduler lock

The adapter passes `Box<OwnedStack>` to `spawn_prepared` at `kernel/src/personality_threads.rs:213`. In `kernel/scheduler/src/lib.rs:305–331`, the `FnOnce` closure captures `stack`, `tls` and `task` by value because it moves them into the new slot. When all slots are occupied, `:310` returns `Error::Capacity` from that closure. Its unused captured owners are destroyed before the closure call returns to `locked`; `locked` still holds its `Enter` guard and exclusive Core access (`:269–274`).

`OwnedStack::drop` now calls `admit_mapping` (`personality_threads.rs:46`), which invokes `Hooks.mapping_stack` before unmapping. An explicitly permitted callback through `Backend::current_stack` reaches `scheduler.current_id()` (`:232–233`, including validation at `:224`). The parent's actual callback also directly calls `scheduler.current_id()` at `kernel/src/browser_guest.rs:221`. That method calls `locked` again (`scheduler/src/lib.rs:333–337`) and hits **`"scheduler reentry"`** at `:271`.

Consequently an ordinary full scheduler aborts instead of returning Clone's honest exhaustion error, even when the caller has a valid owned 1 MiB stack and ample remaining space. `PreparedThread` reserves identity, not capacity (`scheduler/src/lib.rs:28–30`), so successful AllocateTcb does not exclude this path. No registry borrow is needed to reproduce the defect. It occurs before Host unmap, so the corrected terminal mapper-error helper does not address it.

Required correction: arrange that rejected spawn owners are destroyed only after scheduler Core access and its reentry guard have ended, while retaining the caller's required allocation mask. Keep authentic executing-stack admission; do not bypass it or invent a dispatcher range. The existing `try_join` pattern already removes the slot under `locked` and destroys it afterwards (`:345–368`). Add focused evidence for full-capacity spawn cleanup with an admission callback that reads current scheduler identity, not only the numerical policy helper. No implementation or test was performed here.

## Paths accepted at source level

- Map and unmap use `mapping_result` immediately (`personality_threads.rs:123,48`; `mapping.rs:15–16`). `Err` calls the terminal hook without returning through enclosing masks. The hook/constructor contracts explicitly forbid Host access, unwinding and scheduling after poison (`:24–26,87–88`). This closes the original poisoned-Host P1, contingent on the parent's actual fatal implementation honoring that contract. Frames allocation errors before map remain ordinary errors.
- `admit_mapping` invokes the authenticated callback with no live Host borrow and then reads actual RSP (`:31–36`). Numerical admission rejects absent/overflowing bounds, RSP outside the usable range, owner size below 1 MiB and less than 768 KiB below RSP (`mapping.rs:3–11`). Explicit requested sizes below 1 MiB fail before rounding (`lib.rs:14–19`). The allowance is conservative policy, not a measured whole-call maximum.
- AllocateTcb checks admission before masking and again before map. Entropy, InitialThread or TLS construction failure drops the temporary stack through its fresh admission check while the outer allocation mask remains held; no records borrow spans that cleanup. ID/capacity/frame failures before stack creation have no OwnedStack to unmap.
- `with_record` takes the target out and releases the registry borrow before executing its closure (`:109–117`). PrepareStack's map, local failure cleanup and old-stack replacement therefore permit `current_stack` reads. The valid target is unstarted, so removing it does not remove the executing task's proof. Clone similarly releases the registry borrow, but still has the scheduler-capacity defect above. Post-publication registration failure remains terminal.
- Reap releases its lookup borrow before `try_join`. An exited target's stack is destroyed outside scheduler Core access; the currently executing owner remains registered. A live/current target returns `None` from try_join and causes no stack drop while its record is temporarily absent. Quiescent reclamation releases each records borrow before TLS reclamation and stack destruction. Its external quiescence obligation excludes running on a reclaimed child stack. Initial ownership remains parent-retained.
- Authentic Pages, guarded OwnedMapping, real reserved scheduler identity, same-image TLS Owner, `Task::foreign` and the actual upstream helper remain in the construction path. There is no replacement POSIX scheduler or inline fake child execution in the reviewed delta.

The stated parent plan is compatible with these admission rules: return `None` for the bootstrap dispatcher whose stack extent is unknown; reap from the initial owned browser task between pump calls. Initial root mapping through the previously accepted boot flow precedes this adapter. This review does not require guessed boot StackInfo. Final parent activation, component-wide Exit/quiescence, linked helper closure and actual x86 pthread guest acceptance remain separate gates.

## Evidence and exact ceilings

All entries in both `p1-fix/tested.sha256` and `p1-fix/x86-tested.sha256` match the current files at inspection. Saved green output reports seven passing tests. The three mutation reds fail the remaining-space, minimum-owner-size and terminal-before-cleanup assertions; the earlier small-stack red demonstrates acceptance of 16 KiB by the old policy. These exercise policy/result helpers, not the scheduler-capacity callback path. Saved x86 check/object logs finish successfully; symbols define the six exports and retain unresolved `aluminos_libc_thread_enter_v1`. They establish a compile/object boundary, not final link, hardware behavior or guest success. Nothing was rerun.

Exact counts use only `scripts/arch-check.py`'s `code_only` function followed by `\bunsafe\b`; comments/literals are masked and repeated tokens count separately. Parent owns budget updates. These ceilings apply to this snapshot and must be recounted after correction.

| File | Tokens | Current budget | Token lines |
| --- | ---: | ---: | --- |
| `kernel/src/personality_threads.rs` | 22 | missing | 18, 19, 35, 41, 54, 57, 58, 61, 62, 89, 101, 139, 156, 162, 169, 182, 197, 212, 216, 217, 223, 232 |
| `personality/libc/thread-runtime/src/lib.rs` | 20 | missing | 38, 51, 61, 69, 71, 71, 71, 73, 80, 85, 86, 87, 89, 90, 93, 95, 100, 101, 104, 106 |
| `personality/libc/thread-runtime/src/mapping.rs` | 0 | missing | — |
| `tests/personality-threads/src/lib.rs` | 0 | missing | — |
| `arch/x86_64/personality_tls.rs` | 7 | 5 | 140, 178, 209, 231, 234, 252, 254 |

Reviewed source SHA-256 identities (not commit IDs):

```text
d4920db97f42869cfeb760d85eab6395d8f66791d169856ca406ebd80647dcdb  kernel/src/personality_threads.rs
1a2e558d837b914564a3adb0c729876b3c80e1de48f766128a0dd4b4a0ad9a70  personality/libc/thread-runtime/src/lib.rs
4c46abf792ec304b0f0c597f0cc750dd5dc4ce0093a218ca3b6dbaa1283c7918  personality/libc/thread-runtime/src/mapping.rs
d17d6220bf20a1be231836def91cf8ea594860b25374141375dad0b6a16041d6  kernel/scheduler/src/lib.rs
7cb2f97a2ee386cb95e11f61f061e18308d58ff493023d80bc03e1b2196593d3  arch/x86_64/personality_tls.rs
fa5f86336a5e2d81521d0b3794c2a5feaa6b521c4a66ababea801233ace158d4  tests/personality-threads/src/lib.rs
```
