# Win64 synchronization objects

Standalone Wave 4 package. [c_abi.derp](c_abi.derp) exports 16 functions. [model.derp](model.derp) defines the four ABI records and object transitions. The coordinator owns Rust wiring and subsequent guest validation.

## Coordinator wiring

1. Add `"win64_sync_objects"` to [DERPL_CRATES](../../kernel/build.rs#L275). Follow [win64_pipes_ffi](../../kernel/src/derpl_bridge.rs#L27) with a private module including `concat!(env!("OUT_DIR"), "/win64_sync_objects_ffi.rs")`. Use the generated safe Rust functions. Existing kernel symbols `derp_trap`, `memcpy` and `memset` suffice. Reserve the aligned handle range 0x54000000 through 0x54fffffc, immediately after the snapshot range. Route close, duplicate and query by handle family.
2. Replace both fast and slow event, mutex, semaphore and thread object operations together. Include timer, I/O, cancellation and process-exit events. Splitting one array into independent polls recreates the [mixed wait bugs](AUDIT.md). Keep file state, SRW/CV/address queues, APCs, registration tokens, clocks and the live TID-to-PID map in Rust. Resolve process waits to authorized per-waiter event aliases before entry, preserving order and identity. Use the actual caller PID and full TEB TID. Zero IDs are reserved.
3. Validate creation and open policy in the adapter. Intern names as collision-free, stable nonzero u64 IDs shared across kinds and PIDs. Keep the mapping for the session. Name zero means anonymous. Pass initialized, disjoint kernel locals for all mutable references, never guest addresses. Maintain adapter metadata for SAME_ACCESS, inherit and CLOSE_SOURCE. Resolve source and destination process permissions before duplication. Serialize these multi-step operations and process admission against teardown.
4. At [the wait entry](../../kernel/src/win64_runtime.rs#L7161) snapshot 1 through 64 checked handles into `Handles.items`, zeroing unused elements. For a zero timeout call `ws_probe_wait`. For a blocking call sample the wake epoch, then call `ws_arm_wait` once. Only code 258 leaves an armed request. Sleep with the existing epoch, timer and shutdown checks. On wake call `ws_finish_wait(pid, tid, false)`. A pending result keeps the request. At timeout or cancellation call it with true to remove the request and collect any grant that already won. Never re-probe an armed TID. Return a committed grant even if the deadline just expired. Deliver every returned `Wakes.tids[..count]` through `wake_tids` after dropping adapter locks, including on close. A wake is a prompt to collect the result.
5. For [registered waits](../../kernel/src/win64_runtime/registered_wait.rs#L98), keep the worker, PID-keyed token, callback state and cancellation ordering in Rust. Use `ws_pin_registered` with false for an observed event, thread or semaphore and true for an event to signal on callback completion. Keep private aliases out of the guest handle map and close on all rollback and final-use paths. Reject synchronous self-join. Resolve process observations to their exit event first.
6. On [worker exit](../../kernel/src/win64_runtime.rs#L3201) call `ws_complete_thread` even if the thread object has already closed. It clears the exiting TID's queued state, records the first exit code, abandons all owned mutexes and dispatches once. Retire a PID with `ws_retire_process` only after closing admission, completing its threads and draining callbacks. This removes its waits and aliases. Other PIDs retain their references. Retire the primary PID too at session shutdown. Preserve generation counters. After wiring, exercise mixed named and anonymous waits, timer/pipe signals, callbacks, child shutdown and host validation on Mind and an available Spark.

## ABI and limits

* `ws_create(Create, out)` takes kind 1 for event (manual and initial 0 or 1), 2 for mutex (tid zero or initial owner), 3 for semaphore (initial through maximum, maximum 1 through INT_MAX), 4 for a thread (live tid, no name). Reopening a live TID shares its object. Check target liveness in Rust first. Exit code starts at 259. `ws_query_thread` returns the full TID and code. Zero means success for scalar status functions. Create also returns a valid handle with 183 when a same-kind name already exists, ignoring the new initial state. `ws_open_named` returns 2 for a missing name.
* Normalize rights before entry. Waiting needs 0x100000, setting/resetting/pulsing an event and releasing a semaphore need 2, mutex release needs 1, and thread query needs either 0x40 or 0x800. `ws_duplicate_handle` takes the exact subset to grant. A denied operation returns 5, stale/wrong PID or type 6, exhaustion 8, bad arguments or duplicate WaitAll object 87, an existing armed TID 170, wrong owner 288, and excessive semaphore release 298. Only read scalar outputs after success. Semaphore previous count precedes dispatch.
* `Poll.code` is the winning index, zero for successful WaitAll, 128 plus the first abandoned index, 258 for pending, or UINT32_MAX with `Poll.error` set on failure. Pulse grants only eligible armed waits before resetting. Dispatch scans slots in order without a fairness guarantee. Each grant survives until collected or its owner exits. Close invalidates pending requests that use that exact alias.
* Capacity is 512 objects, 1,024 handles and 64 outstanding waits including uncollected grants. The wake record fits all 64. Each slot issues 4,096 generations then retires permanently. Treat these bounds as integration limits, particularly compared with the [existing fast pool](../../kernel/src/win64_runtime.rs#L876). Measure peak usage before deployment. Lock order descends from the rank 2 queue to the rank 1 linear table. No sleeping, allocation or external callbacks occur inside. Validation borrows the table read-only. Only a nonempty validated plan enters the commit loop under the same lock.

## Verification

DerpL 0.26.0 proved **244 VCs across 61 functions** for the package. A separate model run proved 94 VCs across 10 functions, overlapping the package count. Contracts cover state transitions, permissions, handle encoding, plan selection, status ranges and bounded loops. The proof covers generated obligations. It does not establish a global alias-count invariant, scheduler fairness, or correctness of Rust lifecycle and wake delivery. Production contains no trust blocks. All 17 tests passed with sanitizers and each Miri seed. Five negative cases matched their expected diagnostics. The generated Rust module compiled under no_std with warnings denied. A host-linked Rust smoke test exercised all 16 exports.

| Release target | Archive bytes | Text | Data | BSS | Largest individual frame |
|---|---:|---:|---:|---:|---:|
| x86_64 no SSE | 24,674 | 13,892 | 0 | 113,176 | 760 |
| aarch64 | 24,234 | 12,560 | 0 | 113,176 | 768 |

Sizes are bytes. Frames exclude callers. Run from the repository root. Artifacts, including the host smoke harness, are under the ignored verification directory.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$PWD/target/derpl-verify/win64_sync_objects"
mkdir -p "$V/x86_64" "$V/aarch64"
export TMPDIR="$V"
cd derpl/win64_sync_objects
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
derp verify model.derp --freestanding --no-alloc --target-dir "$V"
derp test . --sanitize --target-dir "$V" -o "$V/suite"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$V"
done
for f in compile_fail/*.derp; do
    log="$V/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$V" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        */inversion.derp|*/reentry.derp) code=DL4005 ;;
        */double_close.derp) code=DL3102 ;;
        *) code=DL3101 ;;
    esac
    grep -q "$code" "$log"
done
derp build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$V" -o "$V/x86_64/libwin64_sync_objects.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$V" -o "$V/aarch64/libwin64_sync_objects.a"
for lib in "$V"/*/libwin64_sync_objects.a; do
    stat -c '%s %n' "$lib"
    size "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -nr | head -1
    llvm-nm -u "$lib"
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod sync { include!("ffi.rs"); }' > "$V/check.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$V/check.rs" --out-dir "$V"
```

## DerpL issues

* DL2002 rejected a decreases clause using a struct field directly. Binding the immutable plan end to an unsigned local allowed the same measure.
* The verifier reported three DL5001 counterexamples for the poll result postconditions when an early return forwarded `failed(plan.error)`, including when the contracted helper was defined locally. Constructing the identical Poll record at that return proved all three conditions. The contracts remain intact.
* No SDK changes, trust escapes or standard library workarounds were needed.
