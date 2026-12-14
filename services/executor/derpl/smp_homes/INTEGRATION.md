# Linking smp_homes

Standalone module for AluminOS `8fa4ad95` and DerpL `bbc069d`. The current Rust runtime is unchanged. Read [the audit](AUDIT.md) before enabling any call sites.

## Coordinator wiring

Add this entry to `DERPL_CRATES` in `kernel/build.rs`. Its existing builder selects the target, builds the archive and generates the Rust module.

```rust
("smp_homes", "services/executor/derpl/smp_homes"),
```

Include the generated file in `kernel/src/derpl_bridge.rs` alongside `scheduler_sync_ffi`.

```rust
#[allow(dead_code, non_camel_case_types)]
mod smp_homes_ffi {
    include!(concat!(env!("OUT_DIR"), "/smp_homes_ffi.rs"));
}
```

Expose typed wrappers for a CPU and generation, a single-use ticket, and a checked `HomeResult`. The generated declarations are safe Rust calls. Keep raw identities private to the bridge. All entries use one per-CPU level-1 IRQ mutex, with no callbacks or blocking capability. Release Rust queue locks before notifications. Both archives require the kernel's `derp_trap`, `memcpy` and `memset`.

| Status | Meaning |
|---|---|
| 0 OK | Success. Check needs_ipi before discarding the result. |
| 1 STALE | Invalid CPU, incarnation, ticket or completion state |
| 2 BUSY | Already admitted or not fully drained |
| 3 CLOSED | Admission stopped |
| 4 FULL | Capacity exhausted. Caller retains ownership. |
| 5 RANGE | Generation or ticket exhausted, deadline overflow or deadline below last expiry |
| 6 EMPTY | No pending timer or none due |
| 7 RETRY | Skip sleep and redispatch |

1. During `smp_runtime::install`, call `smph_admit(cpu)` once per authenticated scheduler before publishing READY. Retain the returned generation through retirement. CPU indices are 0–63. All other calls take CPU and generation first. Check actual topology and the executing dispatcher in Rust. Never treat a scalar generation as authority to dereference a peer scheduler.
2. Reserve `smph_task_begin` before accepting a transfer. Hold its ticket at the lifecycle home across ready, running, sleeping, migration and zombie states. Roll back with `smph_finish(ticket)` on rejected publication. On success publish the payload, then call `smph_wake` on its executing destination. Finish once after join and destruction. Preserve the Rust affinity, migration pinning and wait-domain checks. Quiesce all homes together before retiring destinations.
3. Snapshot `smph_observe().epoch` before draining work and observing device counters. Under the existing outer local IRQ mask, check device observations and deadlines and call `smph_park(seen)`. Only OK permits the hardware sleep sequence. Pair every successful arm with exactly one owner-only `smph_resume`, even after a spurious wake or aborted sleep. The inner mutex restores its incoming mask. Keep the existing architecture-specific final checks and timer programming. Do not mix a WaitDomain snapshot with an smph comparison. Migrate publishers and observers together and preserve independent preemption IPIs to running CPUs.
4. For every successful wake, schedule, cancel or quiesce returning `needs_ipi`, deliver `arch::smp::notify_cpu(result.cpu)` after unlocking. The first publisher owns delivery until the target resumes. Later publications still advance the epoch and coalesce the kick. Do not drop a kick or defer it behind a dependency on the sleeping CPU. Join outstanding senders before hardware teardown.
5. Under the owner’s payload synchronization, register `smph_schedule(now_ns, delay_ns)` and associate the ticket before exposing it to consumers. `smph_next_deadline` peeks. `smph_pop_expired(now_ns)` and `smph_cancel(ticket)` compete for a single claim. Only a successful pop permits delivery. Both winners must call `smph_finish(ticket)` after owner-side destruction. A claimed timer occupies its slot through finish. Preserve absolute deadlines across retries. The table orders by deadline then ticket and rejects overflow. The limits are 256 task reservations and 32 timers per home. Use this for bounded registrations, or aggregate the executor's earliest deadline per owner. Keep its separate native reservation, foreign spillover and FIFO callback policy.
6. Call `smph_quiesce` for every home, join publishers and continue dispatching existing work. Cancel or drain timers, complete all tickets, then require `smph_retire` on every home before releasing resources. BUSY includes an armed dispatcher. Exclude the shutdown coordinator itself from the drained worker set. Keep the existing STOP, FINISHED, hardware stop acknowledgements and filesystem shutdown. Verify the integrated revision on Mind and an available Spark before deployment.

## Proof boundaries

Z3 checks generation and ticket arithmetic, park eligibility, both serialized park/wake orders, coalescing, deadline addition, the minimum against an arbitrary array index, the cleared ticket on writeback, replay rejection, ordered successive expiries and the drain predicate. Saturation permanently disables park within that incarnation. The compiler checks linear consumption and lock levels. No production trust blocks occur in the module.

The proofs assume serialization by the SDK mutex. They do not prove correspondence between all leases and keys over arbitrary histories, foreign ticket custody, producer completion, CPU identity, real interrupt delivery or kernel liveness. The tests exercise those table transitions and concurrent contenders on the host. No kernel boot or physical device verification was performed for this unlinked module.

## Verification

Run from the repository root. Generated outputs and the complete local transcript are under `target/derpl-verify/smp_homes/` (`final.log`, `verify.sh`, `final-smt/` and per-target sections and frame reports).

```bash
set -euo pipefail
d=/home/crab/Projects/DerpL/bin/derp
V="$PWD/target/derpl-verify/smp_homes"
mkdir -p "$V"/{x86_64,aarch64,host,tmp}
export TMPDIR="$V/tmp"
cd services/executor/derpl/smp_homes
"$d" fmt --check *.derp compile_fail/*.derp
"$d" check . --target-dir "$V"
"$d" verify . --freestanding --no-alloc --target-dir "$V"
"$d" test . --sanitize --target-dir "$V" -o "$V/suite"
for seed in 1 7 42; do
    "$d" miri --test . --schedule-seed "$seed" --target-dir "$V"
done
for f in compile_fail/*.derp; do
    log="$V/$(basename "$f").log"
    if "$d" check "$f" -I . --target-dir "$V" >"$log" 2>&1; then exit 1; fi
    grep -F "error[$(grep -oE 'DL[0-9]{4}' "$f")]" "$log"
done
"$d" build . --freestanding --no-alloc --lib --release --target x86_64-unknown-none-elf --no-sse --target-dir "$V/x86_64" -o "$V/x86_64/libsmp_homes.a"
"$d" build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$V/aarch64" -o "$V/aarch64/libsmp_homes.a"
for lib in "$V"/*/libsmp_homes.a; do
    llvm-size -A "$lib"
    llvm-readelf --stack-sizes "$lib" | sort -rn | sed -n '1p'
done
"$d" emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
printf '#![no_std]\npub mod homes { include!("%s/ffi.rs"); }\n' "$V" | rustc --edition 2024 --crate-type lib -D warnings --crate-name smph_ffi - --out-dir "$V"
"$d" emit-h . --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.h"
"$d" build . --lib --release --target-dir "$V/host" -o "$V/libhost.a"
clang -std=c23 -Wall -Wextra -Werror -I"$V" abi_test.c "$V/libhost.a" -o "$V/abi_test"
"$V/abi_test"
```

Format and check passed. Z3 proved 129 VCs across 38 functions. Eight tests passed with sanitizers and on each Miri seed. All five negative cases rejected with the expected diagnostics. The C model exercised 10,000 timer operations and all 256 task slots. A separate Rust smoke run in the scratch verification script called all 13 symbols on each of 64 homes.

| Release target | .text | .data | .bss | Largest frame | Largest export frame |
|---|---:|---:|---:|---:|---:|
| x86_64 no SSE | 14,398 | 0 | 217,600 | 2,072 | 216 |
| aarch64 | 10,212 | 0 | 217,600 | 2,096 | 224 |

Sizes are bytes. The largest frame in both archives belongs to the static initializer `Bank.new`. Frame measurements are per function.

## DerpL issues

- The installed CLI rejects `test --miri`. Its interpreter entry is `miri --test`. The SDK uses the `-none-elf` triples selected by the kernel builder.
- The verifier omitted facts involving `u64.MAX` when instantiating the park/wake contracts at the caller. The dumped SMT showed unconstrained return values. Explicit decimal maxima in those contracts restored the composed proof.
- `IrqOrderedMutex.with` propagates a caller-supplied Block capability. The negative test checks DL4001 with the module's actual nonblocking capability set. Lock ranking independently rejects reentry.
- The static payload destructor is unreachable and intentionally has no frame annotation to avoid the documented clang 18 aarch64 by-value spill. All callable functions are bounded at 4096 bytes. Local builds used clang 23.1.7.
