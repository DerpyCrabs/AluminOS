# Linux process and descriptor core

Standalone DerpL 0.26.0 package. [c_abi.derp](c_abi.derp) defines 22 `lpf_` exports. [AUDIT.md](AUDIT.md) links the corresponding Rust paths. This package has no kernel call sites yet.

## Coordinator wiring

1. Add `"linux_proc_fds"` to [DERPL_CRATES](../../kernel/build.rs#L275). The shared loop builds the archive and emits the Rust module. In [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L6) include `concat!(env!("OUT_DIR"), "/linux_proc_fds_ffi.rs")` in a private module. Reuse the kernel's `derp_trap`, memcpy and memset. Use the generated safe entry points. All inout arguments require initialized, exclusive kernel locals. Copy guest structures separately, including packed epoll events.
2. Resolve capacity before replacing [DescTable](../../kernel/src/linux_runtime.rs#L4920). This build has 16 tables numbered 0–15, 256 descriptors per table numbered 0–255, and 256 system-wide OFD IDs numbered 1–256. The runtime advertises 65,536 FDs per process. Size the pool for the target workload or explicitly reconcile the advertised limit. Splitting one table between two allocators would break lowest-free selection, replacement and final-close accounting. Other limits are 512 total watches, 64 deliveries per call, 128 groups plus permanent init, and 512 live TIDs including leaders.
3. Keep a Rust adapter lock for operations that also mutate Rust state. Reserve resources and validate inputs before commit. Associate each process with a table ID and each OFD with a sidecar holding the Arc, file status flags, wait state and backing resources. Serialize ID reuse through deferred cleanup and fence stale callbacks with an adapter generation. DerpL ranks descend from family (3) through the linear FD ledger (2) to readiness (1). Only the ledger nests readiness. No guest access, allocation, callbacks or parking inside these locks.
4. After wiring, exercise syscall paths on Mind and an available Spark from the same revision. Include dup/close races, failed and successful exec, fork sharing, ET wakeups while parked, timer rearm, vfork completion and competing waiters. Validate user copy errors, final resource drops, host validators and ordinary shutdown. Guest behavior remains untested until that integration.

## Descriptor protocol

Returns are nonnegative on success and negative Linux errno on failure. Check the return before reading any output.

* `fd_alloc(table, file, clo, kind, initial, semaphore)` installs a fresh OFD at the lowest FD. Kinds 0, 1, 2 and 3 select an external pollable object, eventfd, timerfd and epoll. Only eventfd takes nonzero initial state or semaphore mode. `fd_info` returns the OFD ID, descriptor refcount across all tables and FD_CLOEXEC. Zero ID means invalid. Use `fd_set_cloexec` for F_SETFD. Store O_NONBLOCK and offsets on the shared Rust OFD.
* `fd_dup(table, src, minimum, clo)` implements dup with zero/false, F_DUPFD with the requested minimum/false, and F_DUPFD_CLOEXEC with true. Validate signed numbers before narrowing. `fd_dup2` and `fd_dup3` replace atomically. Only dup3 takes flags, either zero or O_CLOEXEC (0x80000). A self-dup2 preserves the flag. Self-dup3 fails. The output `last` on replacement and `fd_close` is zero or the retired OFD ID.
* Use `fd_fork` into an empty reserved table for copied descriptors. Share the table for CLONE_FILES, tracking table ownership separately. Before exec on a shared table, unshare it and quiesce siblings. After successful image preparation call `fd_exec_cloexec`. Call `fd_drain` on final table teardown. Both return the valid prefix length of `Closed.ids`. Each ID reached zero exactly once. Discard its watches immediately, queue Rust cleanup once, and let outstanding I/O pins finish before freeing the sidecar. The core purges watches under the ledger lock. Never use Arc strong count as the descriptor count.

## Readiness and blocking

* `epoll_ctl(table, ep, op, fd, mask, data)` takes ADD=1, DEL=2, MOD=3. Registration identity is (instance OFD, watched OFD, original fd). ADD rejects duplicates, MOD rearms, DEL removes. IN, OUT, RDHUP, ERR, HUP, ET and ONESHOT are supported. ERR/HUP are implicit. Nested epoll returns EOPNOTSUPP. Check external file eligibility in Rust. `epoll_wait(table, ep, maximum, batch)` scans once from the rotating cursor, returning up to min(maximum, 64) distinct entries through parallel events and data arrays. Zero means no ready entries. A positive maximum is required. Pin guest output first because delivery consumes pending edges and disables ONESHOT.
* Feed `fd_ready` a complete readiness mask after each external transition, including falling edges. Resolve a currently live alias under the adapter lock. ET tracks transitions from clear to set. Repeated producer notifications with an unchanged ready mask are coalesced. `eventfd_read/write` take a u64 and update readiness internally. Success returns zero, translated to eight bytes after checking guest buffer length. UINT64_MAX is invalid. Insufficient capacity and empty reads return EAGAIN without changing the balance.
* `timerfd_set` takes an absolute deadline, interval and current time in the same monotonic nanosecond domain. Zero deadline disarms. Rust validates clock and timespec, handles relative conversion, maintains previous-value/gettime information and schedules deadline callbacks. Call `timerfd_poll(now, consume=false)` through a live alias on expiry to publish readiness. Use true for a read. Both return the elapsed count through the output or EAGAIN if early/disarmed. Periodic reads advance from the original phase. If the next deadline exceeds u64, the current count is delivered and the timer disarms.
* For blocking calls save a wait sequence, attempt the transition, register on EAGAIN or an empty epoll batch, recheck the sequence and predicate, then park outside locks. Retry on wake, observing signals, deadlines and group exit. Increment sequences under the adapter gate and deliver deferred wakes after successful reads/writes, timer changes, CTL, readiness, close and exit. Recheck a writer's full amount even when OUT is set. Nonblocking calls return immediately.

## Process protocol

* PID 1 is the permanent adopter. Register a process via `clone(parent, pid, false)` including its leader TID equal to PID. Register siblings with `clone(pid, tid, true)`. Positive IDs above one are unique across live groups, zombies and threads. Reserve a parked worker before registration, prepare an unpublished descriptor copy and drain that copy on failure. Release the worker only after registration succeeds. VM ownership, CLONE flag validation, TLS, clear_child_tid, futex wakeups and the separate vfork exec/exit completion remain in Rust.
* `exit_group(pid, code)` latches the first normal exit code including zero and marks all siblings through a shared flag. Wake workers and use `thread_exiting` to observe it. Call `thread_exit(pid, tid, code)` exactly once per actual retirement, including the leader. A normal leader exit preserves its status while siblings continue. Zero means other threads remain. A positive result is the parent to notify after last-thread cleanup. Also notify PID 1 for adopted zombies. Keep the adapter gate across publication and sidecar detachment so a concurrent waiter cannot reuse the PID prematurely.
* `wait4(parent, target, options, status)` accepts positive PID or −1 and options 0 or WNOHANG=1. A positive return consumes one zombie and writes the encoded normal exit status. No match returns ECHILD. A running match yields zero for WNOHANG or internal EAGAIN for blocking retry. Pin outputs before consuming a zombie. Process-group waits, stopped/continued states, signal death encoding, waitid WNOWAIT and rusage accounting require separate handling.

## Verification

Run from the repository root. All generated files go under the ignored verification directory.

```bash
set -eu
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
export T="$PWD/target/derpl-verify/linux_proc_fds"
export TMPDIR="$T/tmp"
mkdir -p "$TMPDIR" "$T/x86_64" "$T/aarch64"
cd derpl/linux_proc_fds
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$T"
for part in . descriptors.derp readiness.derp processes.derp; do
    derp verify "$part" --freestanding --no-alloc --target-dir "$T"
done
derp test . --sanitize --target-dir "$T" -o "$T/suite"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$T"
done
for f in compile_fail/*.derp; do
    log="$T/negative-$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$T" > "$log" 2>&1; then exit 1; fi
    case "$f" in
        */inversion.derp|*/reentry.derp) code=DL4005 ;;
        */double_close.derp) code=DL3102 ;;
        *) code=DL3101 ;;
    esac
    grep -F "error[$code]" "$log"
done
derp build . --lib --release --freestanding --no-alloc --target x86_64-unknown-none-elf --no-sse --target-dir "$T" -o "$T/x86_64/liblinux_proc_fds.a"
derp build . --lib --release --freestanding --no-alloc --target aarch64-unknown-none-elf --target-dir "$T" -o "$T/aarch64/liblinux_proc_fds.a"
for lib in "$T"/*/liblinux_proc_fds.a; do
    size "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -nr | head -1
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod lpf { include!("ffi.rs"); }' > "$T/check.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$T/check.rs" --out-dir "$T"
```

Package verification proved **434 VCs over 48 functions**. Individual checks proved 404 over 52 for descriptors, 201 over 24 for readiness and 89 over 18 for processes. Counts overlap. The proofs cover bounded selection, preservation of earlier occupied positions for an arbitrary witness, the exact +1/−1 count transition and unchanged other counts, zero detection, flag selection, watch insertion excluding every other index, counter limits, timer advancement, last-thread publication and reaping. Linear checking enforces consumption of the FD lease. These are local contracts and induction steps. Whole-kernel liveness and external resource ownership remain outside their scope.

All 14 tests passed with sanitizers and on each Miri seed. Four negative tests produced their intended errors. The generated no_std Rust module passed with warnings denied. A separate hosted Rust link exercised all 22 exports and compared all 256 descriptors after each of 20,000 deterministic operations against a reference array. See `$T/verify.log`, `$T/sanitize.log`, `$T/miri-*.log`, `$T/smoke.rs` and `$T/smoke.log`.

| Target | Archive bytes | Text | Data | BSS | Largest individual frame |
|---|---:|---:|---:|---:|---:|
| x86_64, no SSE | 28,538 | 14,892 | 0 | 109,640 | 152 |
| aarch64 | 30,706 | 15,636 | 0 | 109,640 | 160 |

The stack measurements exclude nested callers and Rust scratch buffers. All production functions use a 4,096-byte stack bound. Production sources contain zero trust blocks.

## DerpL issues

* On 0.26.0, direct borrowed enum matches on an indexed linear slot in a contract produced a constant zero tag in the SMT dump. A postcondition asserting a just-installed live slot failed, while empty predicates could succeed spuriously. Compare `$T/smt/fn4_install_vc34.smt2` and `$T/smt2/*occupied_vc0.smt2` with `$T/smt3/*lowest_vc3.smt2` and `$T/smt3/*detach_vc0.smt2`. The shipped implementation uses scalar entry fields for search and proofs, and moves the actual linear slot through an inout binding for ownership changes. The latter dump selects the slot tag from the array. Detach checks the lease against the entry before consumption.
* Captured guards outside a mutex closure were unavailable to Z3 inside it. Bounds checks now run inside the relevant closure. Verification from the package entry and individual source files visits different functions, so the commands check both.
* A private helper named `replace` passed freestanding checks but resolved with the wrong signature in hosted tests. It is now `duplicate_exact`. Negative-test statics named like imported private statics also triggered unrelated DL2001 method errors. Unique fixture names isolate the expected lock diagnostics. Compiler and standard library sources were left untouched.
