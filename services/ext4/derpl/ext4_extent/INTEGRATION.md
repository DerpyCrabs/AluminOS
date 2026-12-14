# Connecting ext4_extent

This is a freestanding in-memory reservation and extent core. It exports eleven pointer-free C functions. Registration, owner calls and on-disk changes are outside this package.

## Coordinator wiring

1. Add `("ext4_extent", "services/ext4/derpl/ext4_extent")` beside `vfs_journal` in [DERPL_CRATES](../../../../kernel/build.rs#L276). The shared builder emits `libext4_extent.a` and `ext4_extent_ffi.rs`. Both release archives require only the existing `derp_trap` and `memcpy`.
2. Include the generated module in [derpl_bridge.rs](../../../../kernel/src/derpl_bridge.rs#L36) and keep raw tickets private to typed, non-copyable wrappers. The generated Rust 2024 bindings check offsets, sizes and alignment for `Counts` (20/4), `Extent` (32/8) and `Shape` (16/4).

   ```rust
   #[allow(dead_code, non_camel_case_types)]
   mod ext4_extent_ffi {
       include!(concat!(env!("OUT_DIR"), "/ext4_extent_ffi.rs"));
   }
   ```

3. Start with one serialized owner transaction. Bind the two group slots to real groups for its lifetime. Reserve from the already admitted free ranges selected by [append](../../src/append.rs#L1056) or [create](../../src/create.rs#L204). The maps start empty and track outstanding reservations. Disk admission must still exclude reserved blocks, allocated bits, padding, reserved inode numbers and the journal. Keep the disk group geometry, descriptor checksums, superblock counters and journal overlay in Rust/C. Never copy these synthetic free totals to disk.
4. Load one complete bounded tree by inserting its admitted runs. Clear it with `ee_truncate(0)` when the owner finishes or aborts. Serialize the entire load/edit/compare/clear sequence. Rejection leaves the last accepted state intact. Undo reservations on precommit failure. When ownership passes to durable metadata, retire the matching in-memory reservations. Keep indeterminate commits quarantined until recovery. The caller must track data and split-metadata tickets independently. Splitting, merging and trimming mappings never release tickets or edit disk bitmaps.
5. The tree and group slots are static singletons. Independent mounts or larger working sets need additional scoped storage before enabling concurrent production use. Propagate capacity pressure before publication. Keep the existing whole-tree validation for disk inputs, especially the cross-leaf case in [AUDIT.md](AUDIT.md). After owner wiring, exercise split, truncate, allocation failure, recovery and clean shutdown on Mind and an available Spark from the same revision, including host validation.

## ABI protocol

* `ee_alloc_blocks(group, first, len)` and `ee_alloc_inode(group, index)` claim exact zero-based positions in group 0 or 1. Each pool has 32,768 positions. Reject empty, overlapping or out-of-bounds intervals. A zero ticket reports rejection. Thirty-two live leases share one table. Serial exhaustion fails closed. `ee_free_blocks(ticket)` and `ee_free_inode(ticket)` require the live ticket and correct kind. A stale or wrong-kind ticket changes nothing.
* `ee_counts(group)` recomputes all four bitmap populations under one lock, checks descriptor counts and returns group and aggregate free counts. Reject snapshots with `valid == false`. The linear bank takes IRQ rank 2 before the bitmap mutex at rank 1. Tree operations independently take rank 1. No lock spans a call into Rust or device I/O. A full-range claim scans each bit twice and a count snapshot scans 16 KiB with interrupts masked. Measure that cost before putting these operations on a latency-sensitive path.
* `ee_insert_run(logical, physical, len, unwritten)` uses decoded block counts and half-open ranges. Logical end may equal 2^32 and physical end may equal 2^48. Physical block zero is excluded. Initialized runs permit 32,768 blocks, unwritten runs 32,767. The kernel's separate file-size ceiling still applies. Any logical overlap or physical alias rejects the entire candidate.
* `ee_lookup(logical)` returns the entire containing run. Length zero means a hole. Respect `unwritten` before using the physical mapping. `ee_split(cut)` divides a run at an interior logical block. `ee_merge_adjacent(logical)` requires the exact left key, contiguous logical and physical ranges, matching initialization state and a representable combined length. `ee_truncate(keep)` retains logical blocks below the exclusive boundary. It leaves holes unchanged.
* `ee_validate_invariants()` returns validity, count, leaf count and depth. The packed tree stores four runs inline and up to four leaves of four runs at depth one. Each fourth slot starts a leaf and supplies its index key. Insertion automatically spills and shifts entries across leaves. Shrink compacts them. These bounds describe this core, not the disk format's 340-entry external nodes and five index levels.

## Proof boundaries

Z3 checks the byte population delta of a bit flip, the planned run's exact free/used delta, scan bounds, aggregate conservation for both pools, interval endpoints, predecessor and successor ordering, physical separation, lookup hit containment, split partition, merge endpoints and packed shape bounds. Every mutation validates the candidate before publication. The verifier checks the local contracts and loop invariants. It does not quantify over arbitrary histories of array contents or prove the C codec, disk durability, correspondence of a disk tree to a caller's reservations, or all schedules. The compiler enforces linear consumption and lock ordering. An abandoned integer ticket at the ABI still occupies a tracked slot. Rust must arrange cleanup. There are zero production trust blocks.

## Verification

DerpL 0.26.0 proved **333 VCs across 30 functions** for the package. Direct entry checks additionally reported 159 VCs across 14 functions for allocation and 193 across 22 for the tree. These counts overlap. Formatting and checking passed. All seven tests passed under sanitizers and on Miri seeds 1, 7 and 42, including four concurrent claimants and four competing releases. Four linear fixtures failed with DL3101 or DL3102. The overlap postcondition failed with DL5001 under verification. The generated no_std module passed Rust 2024 with warnings denied. The linked hosted model exercised all eleven exports over 5,000 tree edits, 550,000 lookups, 2,000 allocator operations and a full-group claim/free.

| Freestanding release | .text | .data | .bss | Largest frame |
| --- | ---: | ---: | ---: | ---: |
| x86_64-unknown-none-elf, no SSE | 8,469 | 0 | 17,984 | 664 |
| aarch64-unknown-none-elf | 7,588 | 0 | 17,984 | 672 |

Sizes are bytes from `size -A` and `llvm-readelf --stack-sizes`. The largest frame in each archive is `dl_closure_49`. A frame limit does not bound the full nested call stack. These are cross-builds and hosted tests. No kernel boot or physical storage test was performed.

Run from this directory. The ignored archive retains `suite.log`, the individual reports, SMT obligations, binaries, generated bindings, the host model and the complete command script.

```bash
V="$(git rev-parse --show-toplevel)/target/derpl-verify/ext4_extent"
export PATH=/home/crab/Projects/DerpL/bin:$PATH DERP_STD_DIR=/home/crab/Projects/DerpL/std
mkdir -p "$V"/{host,x86_64,aarch64}
export TMPDIR="$V"
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
derp test . --sanitize --target-dir "$V"
for seed in 1 7 42; do derp miri --test . --schedule-seed "$seed" --target-dir "$V"; done
# Reproduce all checks including negatives, both builds and host model
bash "$V/verify.sh"
```

## DerpL issues

* This compiler accepts `derp miri --test` and the freestanding `-none-elf` triples. It rejected `derp test --miri` and the unsuffixed x86 target.
* The verifier checks arithmetic inside preconditions. Bound the operands before evaluating the exclusive end in the split contract. Package verification selects the entry module and contracted imported bodies. Running each implementation file as an entry also checks uncontracted helpers and closures.
* Use `derp verify` for the overlap fixture. The explicit proof command rejects it. A trial build with `--verify-elide-checks` reported a failed proof and still produced an archive with elision disabled.
* The static linear mutex requires a consuming destructor. Its empty-only `Bank.dispose` has no stack annotation because clang 18 on AArch64 can spill a dead by-value receiver. All callable functions carry `@max_stack(4096)`.
