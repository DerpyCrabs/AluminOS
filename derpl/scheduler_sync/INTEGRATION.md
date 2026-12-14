# Linking the scheduler and wait candidate

Standalone candidate for AluminOS ec94ecc7 with DerpL 744cce0. No production Rust call sites or builds were changed. See [the audit](AUDIT.md) before enabling the I/O adapters.

## Build and verification

Run from the AluminOS root with the current SDK. The five compile-fail files must be checked separately. For production integration use the same release commands on the execution runner with its SDK and Cargo output directory.

```bash
set -eu
d=/home/crab/Projects/DerpL/bin/derp
T="$PWD/target/derpl-verify/scheduler_sync"
mkdir -p "$T/x86_64" "$T/aarch64"
cd derpl/scheduler_sync
"$d" fmt --check *.derp compile_fail/*.derp
"$d" check . --target-dir "$T"
"$d" verify . --target-dir "$T" --freestanding --no-alloc
for m in waits runqueue apc; do
    "$d" verify "$m.derp" --target-dir "$T" --freestanding --no-alloc --json > "$T/$m.jsonl"
done
"$d" test . --sanitize --target-dir "$T" -o "$T/suite"
for seed in 1 7 42 99 1337; do
    "$d" miri --test . --schedule-seed "$seed" --target-dir "$T"
done
for f in compile_fail/*.derp; do
    log="$T/$(basename "$f").log"
    if "$d" check "$f" -I . --target-dir "$T" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        */inversion.derp) grep -q DL4005 "$log" ;;
        */block.derp|*/locked_park.derp) grep -q DL4003 "$log" ;;
        *) grep -q DL3101 "$log" ;;
    esac
done
"$d" build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$T" -o "$T/x86_64/libscheduler_sync.a"
"$d" build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$T" -o "$T/aarch64/libscheduler_sync.a"
"$d" emit-rust-ffi . --freestanding --no-alloc --target-dir "$T" -o ffi.rs
"$d" emit-h . --freestanding --no-alloc --target-dir "$T" -o ffi.h
rustc --edition 2024 --crate-name scheduler_sync_ffi --crate-type rlib -D warnings ffi.rs --out-dir "$T"
"$d" build . --lib --release --target-dir "$T" -o "$T/libhost.a"
clang -std=c23 -Wall -Wextra -Werror abi_test.c "$T/libhost.a" -o "$T/abi_test"
"$T/abi_test"
```

Check and formatting passed. Z3 proved 204 conditions over 46 functions in the package. Individual module checks proved 71 for waits, 121 for runqueue and 59 for APCs, with shared dependencies counted in each. All 17 tests passed with sanitizers and on each Miri seed. All five negative cases produced the expected diagnostics. Both archives exported 11 functions. The largest frame in llvm-readelf --stack-sizes was 1704 bytes on x86_64 and 1168 on AArch64. These are individual frames and exclude guest code and Rust stack use. Generated C and Rust bindings passed host link and execution checks.

Z3 proves the generated obligations for the stated contracts and loop invariants. The JSON reports include assumed preconditions, indirect calls and bodies outside verification scope. Fair scheduling over time, complete ordering of all possible thread schedules, hardware IRQ behavior and Rust callback effects remain outside those proofs. The host model uses IrqGuard without privileged instructions. The freestanding boundary creates the linear IrqMasked proof after saving IF or DAIF and restores the original state. OrderedMutex with a constrained callback gives runqueue → wait shard → APC queue remaining budgets of 3 → 2 → 1. LinearIrqLock is terminal. The SDK's IrqSpinMutex.with_lock accepts a generic effect and supplies no ranked callback or IrqMasked proof, so the candidate uses explicit masking around these checked locks. Do not mask twice.

## Coordinator changes outside this directory

1. In [kernel/build.rs](../../kernel/build.rs#L20), watch the source directory, pinned DerpL compiler and SDK. Set the build working directory to CARGO_MANIFEST_DIR/../derpl/scheduler_sync. Match Cargo TARGET x86_64-unknown-none or aarch64-unknown-none to the corresponding command above. Use OUT_DIR for the target-specific build cache and OUT_DIR/libscheduler_sync.a for the result. Fail on any compiler error. Emit `cargo:rustc-link-search=native=<OUT_DIR>` and `cargo:rustc-link-lib=static=scheduler_sync` once for aluminos-kernel. Supply memcpy, memset, memmove and a single non-returning `#[unsafe(no_mangle)] extern "C" fn derp_trap(message: *const u8, length: usize) -> !` shared with the other candidates. The trap path must terminate without allocation, lock acquisition or unwind.
2. In [kernel/src/main.rs](../../kernel/src/main.rs), add the following module. The local allowance handles the generated crate-level no_std attribute under the kernel's deny-warnings policy. This form passed a Rust 2024 module link check. To call it from the separate scheduler crate, install a typed function table via the existing scheduler host interface or expose the same binding as a common no_std dependency. Keep the final native link in the kernel.

   ```rust
   #[allow(unused_attributes)]
   #[path = "../../derpl/scheduler_sync/ffi.rs"]
   mod scheduler_sync;
   ```
3. Map stable, nonzero scheduler IDs to Rust-owned contexts. Supply a consistent weight and Q32 inverse from entity.rs, slice_ns and class_id 0 critical, 1 fair or 2 idle. Use alum_rq_enqueue for admission or wake, alum_rq_pick at [dispatch](../../kernel/scheduler/src/lib.rs#L1428) with current critical-budget availability, then alum_rq_finish once per completed dispatch with uncharged elapsed ns and the sleep flag. Zero ID means no task. Re-enqueue the returned entity if runnable. Serialize home transitions, including finish and requeue, to preserve slots. Limit to 64 homes and 256 total residents per home including current. Rust retains admission, CPU affinity, PELT, timer budgeting, context switches, priority changes and migration. Resolve queued migration and tick integration before replacing the sole authoritative queue. Do not run two independent selectors.
4. Pin a collision-free mapping from process, object kind and address or object identity to slots 0–1023. Each accepts 32 tickets. Capture the TID epoch and alum_wait_epoch before probing. Use alum_wait for address, object or SRW, and alum_cv_sleep for [CS](../../kernel/src/win64_runtime.rs#L11113) and [SRW](../../kernel/src/win64_runtime.rs#L11068) sleeps. Only enter with interrupts enabled and no kernel spinlock. Provide non-null synchronous C callbacks. The park callback rechecks the predicate after publication and calls [win64_home_wait_adaptive](../../kernel/src/win64_runtime.rs#L6734) with the original TID epoch and deadline. Return 5 on timeout, 6 on cancellation and 2 for a retry. The wrapper returns 1 for a granted ticket, 2 for changed or busy, 3 for capacity, 4 for invalid, 5 for timeout and 6 for cancellation. Notification requires another object predicate check. Handle backpressure before relinquishing resources. Never sleep after a rejected registration.
5. For CV unlock return the saved CS depth or a nonzero SRW-mode cookie, zero on failure. Relock must restore that exact state and return nonzero on success. Use alum_wake mode 0 for notification, 1 for shared release or 2 for exclusive release. Use the same SRW modes for acquire and try-acquire. Replace all fast and slow SRW paths together. Pass the returned tids up to count to [wake_tids](../../kernel/src/win64_runtime.rs#L2908) after unlocking. Do this even if another timer or cancellation fired. Release a reserved grant if its owner is exiting. Shared release requires the caller to validate reader ownership. Do not recycle a key until all notifications, registrations and grants have quiesced.
6. Assign a mailbox slot 0–511 and strictly increasing nonzero owner per incarnation with alum_apc_attach. Capture both at I/O issue. Reserve capacity before accepting work, with at most 16 pending entries per mailbox. Replace [queue_io_apc](../../kernel/src/win64_sysinfo_fs.rs#L595) with alum_apc_queue and wake the target TID after every successful enqueue. Preserve an owned, pinned OVERLAPPED and buffer until completion. Keep guest state valid across detached delivery. On exit call alum_apc_retire to close admission and discard queued items. If the matching owner is draining, defer teardown and retry retirement after callback return. Never spin inside the callback.
7. For [single-object Ex](../../kernel/src/win64_runtime.rs#L10697), multiple-object Ex, SleepEx and alertable ports, save the TID epoch before alum_alertable_wait. The park adapter must use that saved epoch and return 258 on epoch change or timeout so dispatch checks again. Retry spurious wakes against the original deadline. Preserve a consumed object result. Delivery returns 0xc0, invalid owner or disabled IRQs return u32::MAX. Nested alertable calls return 258 immediately, even for ready objects. Do not loop inside a reentrant callback. The invoke adapter validates routine and guest state, restores the issuing TEB and calls [callback](../../kernel/src/win64_extended.rs#L74) with error, bytes and OVERLAPPED. All adapters must return normally, including intercepted guest exit or exception paths. Rust must enforce no external spinlocks, no unwinding across C and lifetime safety. Use separate multi-object arbitration as explained in the audit.
8. After linking, validate the same revision through the normal Mind and available Spark workflow and on the affected ThinkPad. Exercise guest waits, callback recursion, cancellation, pipe completion, teardown, host validators and clean shutdown. These standalone builds have not booted the kernel.
