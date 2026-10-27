# Libc exports and activation — independent source review

Date: 2026-10-27. Verdict: no concrete ABI, ownership or activation source blocker found in the frozen 24-wrapper subset under its documented unsafe contracts. This accepts the reviewed adapter source, not final-image activation, native execution, or Ladybird readiness. Policy registration remains an integration gap noted below.

Only this audit was written. No implementation edits, builds, tests, VMs, agents or commits were performed. Local saved evidence was read; the pinned allocator header and its FdToPath consumer on Spark2 were inspected read-only. Backend/TLS/linker/context/scheduler implementation review belongs to the separate reviewer and is not duplicated here. The parent's ongoing genuine C++ kernel link experiment is not an outcome established by this review.

## Frozen inputs and evidence

All 16 entries in `personality/libc/runtime/evidence/tested.sha256` match the current files, including source, tests, Cargo files and verification script. In particular:

- `src/activation.rs`: `a56db1801f64ce6f96f8accabdf2ad501866c35f9e98373db0ec9d6172cc9e52`.
- `src/boundary.rs`: `bad19a8beb9605104ad505840455543631dcdb69cb6ba63492283c3d65a7de5f`.
- `src/exports.rs`: `45101b9854d151bebc0c7c576269a0e2232104e1e76b00704eaf43e1c42d1d9e`.

`evidence/green-host.log:11` and `:21` record four boundary tests and eleven core tests passing. One of the four is the subprocess helper, which returns immediately in the ordinary suite (`tests/boundary.rs:302`); the parent test separately invokes six fatal/unwind cases (`:335`). Thus “15 tests” is accurate as the harness count, not fifteen independent native execution scenarios. All five saved red logs contain assertion failures, with commands returning 101 in `evidence/commands.json`; the controls target exact free, shared cursor, fini repeat, configured stat principal and context rejection. These are saved results, not reruns or independently signed build provenance.

`abi/target.c:9` checks pinned x86 sizes/offsets/constants and `:35` checks all 24 C declaration types. The recorded target-header hashes match the current `runtime-v1.h`, `startup-v1.h` and `abi/target.c`. The Rust signatures were independently compared to those declarations: pointer mutability, argument order, `Dup2(fd, flags, newfd)`, C bool, LP64 counts/off_t/time_t, positive errno, void and diverging returns agree. The C probe checks declarations against C types; it does not mechanically compare Rust definitions or execute a mixed-language call. `src/abi.rs:4`/`:10` provide repr(C) layouts, with Rust size/alignment/selected-offset assertions at `:30`. No x86 mismatch was found. This is x86-only acceptance, not approval to instantiate these stat layouts on AArch64.

The saved freestanding command explicitly uses `-C panic=unwind`. `tests/personality-backend/evidence/export-check.txt:1` reports the real Backend's 24 definitions; this is object/symbol evidence, not a final link or an execution test. ADR0058 accurately retains these limits.

## Consequential source findings

1. **Activation and short state borrows are coherent.** `src/activation.rs:309` publishes an immortal shared runtime with release/acquire ordering and rejects replacement. `:321` fails fatally before publication. `:192` checks the owning non-IRQ context and synchronous reentry; `:197` masks IRQs, claims busy, forms the sole mutable State reference, and drops the busy-release guard before restoring the incoming IRQ mask. The unsafe Sync implementation at `:142` depends on the actual backend's context predicate and mask contract (`src/native.rs:145`, `:158`), not the atomic flag alone. No claim is made here that the separate concrete implementation fulfills that contract.

2. **No adapter state borrow or locally acquired IRQ guard crosses scheduling or callbacks.** Constructor callbacks run after the begin-start borrow ends (`src/activation.rs:221`); fini callbacks similarly run after their permit is obtained (`:229`). FdToPath releases the descriptor borrow before allocation (`src/boundary.rs:240`), and FutexWait releases it before compare/park (`:290`). Yield and ThreadExit directly call the shared backend (`:382`, `:386`). Shared runtime/backend references and a shared atomic futex reference remain live as intended; no exclusive State reference is passed into a scheduler. Incoming caller-held masks and backend-internal guards remain integration obligations, not something this wrapper can release.

3. **Exact allocation ownership and tracked wait pins are preserved.** `src/memory.rs:29` rejects zero/oversized requests, reserves capacity and verifies the returned lease's rounded size/alignment. `:60` matches both base and original requested size; pinned, wrong-size, interior and duplicate frees cannot release ownership. `:72` takes the slot before dropping the exact lease. Outstanding leases intentionally survive ledger destruction through ManuallyDrop. FutexWait pins the entire four-byte word inside the requested extent and unpins on every normal Result return (`src/boundary.rs:280`; `src/memory.rs:77`). No slot can be freed/reused while that pin exists. This does not validate arbitrary mappings, pin every C pointer, or make stack/image futex storage immortal: non-ledger storage and atomic access discipline remain caller/backend obligations. Wake is nonscheduling under the backend contract and does not need a suspended-wait pin. Unexpected panic is fatal at the C boundary, not a recoverable path that promises pin cleanup.

4. **FdToPath uses the correct allocator family.** `bridge/allocator.cpp:5` and `:8` call the actual global-namespace pinned `getAllocator().allocate/free`, both noexcept. `evidence/bridge-command.json` records the pinned internal-header recipe with exceptions disabled; `bridge-symbols.log` retains both bridge symbols and the real allocator/pool dependencies. Spark2's `native-source/mlibc/options/internal/include/mlibc/allocator.hpp` has SHA-256 `f9b8ef7d38be9ae87de31489a158978dac1f294f6960199fede54df9770aa6a4`, matching the saved transitive input. Its `options/ansi/generic/file-io.cpp:491` obtains FdToPath output and `:499` frees it with this same allocator. `src/boundary.rs:233` snapshots and validates the path, allocates len+1 outside state, copies/terminates, and publishes only after success. There is no remaining fallible operation requiring rollback after allocation. The configured free callback is not called by this path: ownership goes to upstream, which frees it directly. The host test uses a page-allocator stand-in to establish reentry/ownership behavior, not execution of the real C++ bridge. Binding Config to these authentic bridge functions remains an unsafe activation obligation (`src/activation.rs:147`).

5. **Lifecycle and TCB membership have explicit authority limits.** `src/activation.rs:331` validates bounded vectors and trailing NULL entries once; Startup returns the retained writable storage repeatedly (`src/boundary.rs:341`). Initialization executes preinit then supplied init order exactly once; the caller must supply genuinely sorted retained arrays and ready TLS/canary. `src/lifecycle.rs:43` permits only Live-to-Finishing and makes recursive/repeated fini a no-op; reverse callbacks and completion occur outside the borrow. This is not task quiescence, an unload mechanism or proof of C++ teardown completion. `src/activation.rs:247` rejects duplicate TCB pointers/task IDs and capacity overflow; `:286` looks up membership without dereferencing a caller's TCB. ThreadGetname maps unknown membership to ESRCH and a short buffer to ERANGE (`src/boundary.rs:312`). Authentication is the unsafe registrar's obligation, not inferred from eight-byte alignment or a numerically valid TaskId. Unregistration requires off-task quiescence (`src/activation.rs:272`); tests' zeroed storage is a registry model, not a constructed upstream TCB.

6. **Stdio ownership and stat translation are substantive.** `src/activation.rs:174` transfers actual optional capabilities into descriptors 0–2; absent capabilities stay closed. `src/descriptors.rs:36` adopts ownership, `:129` releases only the final reference, and `:140` preserves shared-description semantics through replacement, including alias replacement. Capacity is checked before native open/create/truncate. Read/write use actual backend counts and shared cursors. Native errors and partial-output guarantees still depend on NativeServices. `src/boundary.rs:180` implements none/path/fd/fd_path, supported AT flags, cwd and owned-directory-relative lookup. Unsupported flags fail before publishing stat. `src/activation.rs:58` preserves object/link/time metadata, checks size/nanoseconds/storage, maps explicit principal and permission policy, zeros padding, and reports the documented logical ceil(length/512) blocks. That block count is not physical storage accounting. No fabricated descriptors, default identity, or arbitrary native storage-to-device cast was found.

7. **No-unwind is correctly scoped to C entry.** The 24 exports in `src/exports.rs:10` onward use ordinary extern C, not C-unwind. Callback and allocator function-pointer types also use C ABI (`src/activation.rs:12`, `:24`). Explicit preactivation/context/reentry/lifecycle failures use nonreturning fatal paths. The host subprocess test requires abnormal termination and “cannot unwind” for an injected backend panic (`tests/boundary.rs:335`). This supports the language-boundary mechanism; it does not prove the final kernel's panic/fatal infrastructure. The whole image may retain panic=unwind. No image-wide panic=abort change is required by this review.

## Exact unsafe budgets and policy gap

Counts below use the repository's `scripts/arch-check.py:21` comment/literal masker and its unsafe-keyword counting rule, extracted solely for source counting. The policy checker itself was not run. Attributes count; macro expansion is not counted again.

| File under personality/libc/runtime/ | Unsafe tokens |
| --- | ---: |
| src/abi.rs | 0 |
| src/activation.rs | 16 |
| src/boundary.rs | 43 |
| src/descriptors.rs | 0 |
| src/exports.rs | 72 |
| src/lib.rs | 0 |
| src/lifecycle.rs | 0 |
| src/memory.rs | 1 |
| src/native.rs | 2 |
| src/services.rs | 0 |
| tests/boundary.rs | 16 |
| tests/core.rs | 7 |
| tests/support/mod.rs | 4 |
| **Total** | **161** |

Production source totals 134; test source totals 27. Exports contribute exactly 24 unsafe no_mangle attributes, 24 unsafe function declarations and 24 unsafe forwarding blocks. C++ allocator code is outside this Rust keyword budget, not outside ownership review.

**Integration finding:** the inspected `unsafe_budget.toml` contains no entries for these runtime files, and `arch/layers.toml` contains no runtime crate registration. `scripts/arch-check.py:146` rejects missing budgets even for zero-count Rust files, and `:158` onward requires a layer for each package. The isolated `[workspace]` at `personality/libc/runtime/Cargo.toml:11` does not exempt these sources from that scan. Register the reviewed exact budgets and layer during parent integration; this audit does not claim policy acceptance or edit those files.

## Acceptance limits

The unsafe C memory contract at `src/boundary.rs:78` requires accessible live ranges, nonoverlapping output/input storage and no conflicting accesses. Alignment, NULL and integer-overflow checks cannot authenticate arbitrary nonnull pointers or establish provenance. Parent-supplied callbacks, vectors, allocator functions, TCBs and page leases must remain authentic and live. The 4096-byte path bound, bounded F/M/T tables, fixed cwd, supported open flags and owner-only creation modes are explicit subset limits, not full libc/Ladybird compatibility.

Acceptance remains conditional on the separate backend review and parent integration: authentic context/mask behavior, real allocator wiring, stable runtime storage, initial TLS/TCB/canary, retained callback order, resource/task quiescence, final no-unwind/fatal behavior, genuine link and native execution. Saved model tests and 24 exported symbols cannot substitute for those gates. No guest evidence was supplied or executed here.
