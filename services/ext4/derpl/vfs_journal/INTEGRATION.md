# Connecting vfs_journal

This package implements in-memory ordering decisions for one active volume and one transaction through checkpoint. Rust owns disk I/O, block contents, names, credentials, ext4 generations, actual file references and recovery. No Rust or kernel wiring changes are part of this package.

## Coordinator steps

1. Add `"vfs_journal"` to [DERPL_CRATES](../../kernel/build.rs#L275). The shared builder emits `libvfs_journal.a` and `vfs_journal_ffi.rs`. [The local DerpL check](../../scripts/local-check.sh#L73) reads the same list. Include the generated private module in [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L6) and reuse the kernel's non-returning `derp_trap` and `memcpy`.

   ```rust
   #[allow(dead_code, non_camel_case_types)]
   mod vfs_journal_ffi {
       include!(concat!(env!("OUT_DIR"), "/vfs_journal_ffi.rs"));
   }
   ```

2. Expose typed Rust owner operations around the 27 safe imports in [c_abi.derp](c_abi.derp). Keep handle, pin, node, claim and reservation tokens in separate types. Zero indicates failed token acquisition or missing node. False means rejection. A rejected operation transfers no ownership. Keep the token and diagnose the phase, identity or capacity constraint before retry. The by-value records `Journal`, `Node`, `Pair` and `Epochs` occupy 40, 40, 16 and 24 bytes, all aligned to 8. The generated module checks field offsets.
3. Bind this singleton to one mount lifetime. The existing Rust journal can accumulate several commits before checkpoint. Using this state machine as an enforcing gate requires serialization through durable checkpoint, or extending it to retain multiple transactions before enabling that workload. Never acknowledge a synthetic checkpoint to admit the next transaction. Keep independent journals for concurrent mounts. An aborted instance stays read-only until fresh initialization after recovery.
4. After wiring, verify the same changed kernel on Mind and an available Spark with ordinary boot, concurrent rename/unlink, file sync, error injection, recovery, normal shutdown and host root validation. The standalone build does not exercise those device paths.

## Journal protocol

* `vj_read()` snapshots running, committed and checkpointed IDs, phase, handle and pin counts, abort and body-flush flags. Zeroed storage is Checkpointed (0). `vj_start()` advances the 64-bit ID once and enters Running (1). IDs stop at exhaustion. Associate the ID with the actual compound transaction independently of the wrapping JBD2 disk sequence.
* Acquire `vj_open(tid)` before admitting mutation. Register each dirty ownership unit using `vj_dirty(tid, lease, key)` with a nonzero stable key. The 64 shared slots hold linear `TxLease` and `BufferPin` values. Rust retains the matching resources. Reserve capacity before modification. For transactions exceeding the slot bound, pin an immutable Rust-owned batch under one key and keep every member pinned until batch retirement. Close each lease once with `vj_close`. Tickets include a serial and slot index, so reuse cannot authorize stale completion.
* `vj_lock(tid)` enters Locking (2), allowing already open handles to finish dirtying. `vj_begin_commit(tid)` enters Committing (3) only after the last close. On successful ordered data and journal body FLUSH, call `vj_body_durable(tid)` before submitting the commit record. Call `vj_commit_durable(tid)` only after the matching FUA write or trailing FLUSH completes. This enters Committed (4). Use [commit.rs stages 5–8](../../services/ext4/src/commit.rs#L285). Deferred metadata, a request submission and a writeback reply alone supply no durable acknowledgment.
* Call `vj_unpin(tid, pin, key)` after the corresponding home data is safe to retire. Require all pins retired and a successful home checkpoint barrier before `vj_checkpoint(tid)`. Never infer permission to reuse a dirty buffer or disk inode from namespace removal.
* On terminal journal I/O failure call `vj_io_failure()` immediately, stop dispatch, quiesce device users, close handles and transfer each pin to a Rust recovery quarantine with `vj_quarantine`. Quarantine consumes the in-memory ticket only after all handles close. It grants no reuse or persistence and advances neither durability counter. Inspection, claim cancellation, reference drops and reservation release remain available. Do not clear the recovery marker or report clean shutdown.

## Namespace and lock order

* `vj_order(a,b)` returns ascending inode identities. Reserve both nonzero identities with `vj_reserve` before lookup and mutation. Use the same ID twice for a single inode. At most 16 disjoint reservations coexist. Conflicts return zero immediately. Acquire no additional reservation while waiting with another held. Release with `vj_release(ticket)` on every exit after publication or cancellation. Keep source and destination semantics separate from rank order. Z3 proves strict increase for unequal identities and excludes opposite nontrivial edges between arbitrary ordered pairs. Transitivity excludes a longer cycle. Equal IDs take one reservation.
* Journal admission holds IRQ rank 3. The linear bank, namespace ledger and reservation table are separate rank-2 locks. Epoch publication takes rank 1. No operation nests equal ranks or holds a spinlock across Rust I/O. The exported functions take no pointers. There are no production trust blocks.
* Use `vj_track(ino,parent,directory,opened)` for a real inode with parent zero or a high-bit virtual inode with a live directory **ticket** as parent. The ledger admits 64 nodes. Backpressure at capacity before publishing a virtual entry. Unlike the Rust 4,096-node cache, it cannot cover that entire working set simultaneously. Track the first open atomically with creation. Pair each later `vj_get` with `vj_put`, including regular-file references currently counted separately. Pass the original ticket through rekey and final close. `vj_inspect` returns both identities, parent dependency, attempt, references, directory and orphan flags.
* Claim top down with `vj_claim(ticket)` once the parent is real. Call `vj_materialize(ticket, attempt, real)` for the matching completed create, or pass real zero to cancel that attempt. Serialize Rust rekey, name publication and cache invalidation with the owner. A stale completion cannot publish over a retry. If disk creation succeeded but publication fails, stop and reconcile the existing disk identity before retrying.
* Mark the last name removed with `vj_unlink`, including replacement victims. Open orphans retain their identities. `vj_reap` removes the record only after the last put, with no pending children or claim and a valid parent for virtual nodes. `vj_forget` evicts only unreferenced linked real records with no dependent children. Real orphan reclaim also requires Rust's final-alias check, journal protection and device completion.
* `vj_epoch_read()` returns a coherent triple. `vj_epoch_bump(mask)` advances dcache (1), icache (2) and directory listings (4) atomically for selected bits. Zero, invalid masks and overflow fail without partial updates. Virtual creation, successful materialization and unlink bump all three internally. Use mask 7 for rename under the reservation, invalidate both names, parents, moved inode and victim, then release. Keep Rust's directory-prefix and file-cache sequence checks. Capture versions before lookups, revalidate before publishing and serialize writers across the Rust cache update. On exhaustion stop publication. The epoch API cannot make a series of independent Rust writes atomic.

## Verification

DerpL 0.26.0 proved **175 VCs across 48 functions** with Z3. All 11 tests passed under sanitizers and on each Miri seed. Four workers stressed reversed reservations, handle churn, references and 128 epoch updates. Separate races closed one lease and retired one pin exactly once. Four negative fixtures rejected both leaks (DL3101), double move (DL3102) and a rank inversion (DL4005). The generated Rust 2024 module compiled under `#![no_std]` with warnings denied. A hosted Rust smoke program also linked and ran the journal, namespace and epoch protocol.

| Release target | .text | .data | .bss | Largest frame | Archive bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86_64-unknown-none-elf, no SSE | 13,174 | 0 | 5,136 | 2,056 | 26,978 |
| aarch64-unknown-none-elf | 13,432 | 0 | 5,136 | 2,080 | 26,938 |

Section sizes are bytes from `size -A`. Including read-only data, GNU size reports text totals of 13,486 and 13,528 respectively. Both maximum frames belong to `Bank.dispose`. The 4,096-byte annotation bounds individual frames. Z3 covers generated obligations for the transition, admission, release, ordering, epoch, bounds and loop contracts. Linear moves and lock ranks are compiler checks. Slot-to-counter correspondence across arbitrary executions, Rust ownership, truthful barrier reports, power-loss recovery and every possible schedule are outside these results.

Run from this directory. The ignored output directory also contains `host/smoke.rs` and the hosted archive.

```bash
set -eo pipefail
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$(realpath ../..)/target/derpl-verify/vfs_journal"
mkdir -p "$V"/{x86_64,aarch64}
export TMPDIR="$V"
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
derp test . --sanitize --target-dir "$V"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$V"
done
for f in compile_fail/*.derp; do
    log="$V/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$V" >"$log" 2>&1; then exit 1; fi
    grep -F "error[$(grep -o 'DL[0-9]\+' "$f")]" "$log"
done
derp build . --freestanding --no-alloc --lib --release --no-sse --target x86_64-unknown-none-elf --target-dir "$V/x86_64" -o "$V/x86_64/libvfs_journal.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$V/aarch64" -o "$V/aarch64/libvfs_journal.a"
for a in "$V"/{x86_64,aarch64}/libvfs_journal.a; do
    size -A "$a"
    llvm-readelf --stack-sizes "$a" | sort -rn | sed -n '1p'
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod vfs_journal { include!("ffi.rs"); }' > "$V/consumer.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$V/consumer.rs" --out-dir "$V"
```

## DerpL issues

* The verifier rejected `return EMPTY` for the missing-node postcondition with DL5001 even though the constant record has ticket zero. Explicitly assigning the sentinel ticket in `lookup` makes the field visible to the proof.
* A named module constant in `decreases(CAP - i)` triggered DL2002. An unsigned local bound works. The static journal initializer also needs explicit fields because `..default` requires declared field defaults.
* The linear IRQ mutex requires a consuming destructor. The static bank has an empty-only disposal precondition and uses `[Slot.Empty; CAP]` for zero initialization. The ordinary hosted suite shares globals, so the irreversible abort test is last. No reset hook or compiler changes were needed.
