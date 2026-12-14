# Wiring mem_frames

This package implements bounded mapping metadata. The coordinator owns kernel changes. Keep the authentic Rust Pages, shared extents, page tables and hardware invalidation protocol alive through the handoff. See [the audit](AUDIT.md) for call sites and hazards.

## Build and ownership

Add `"mem_frames"` to `DERPL_CRATES` in [kernel/build.rs](../../kernel/build.rs#L275). The shared helper selects the target, builds the archive and generates the Rust module. In [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L6) include it privately and expose typed operations to the relevant owners.

```rust
mod mem_frames_ffi {
    include!(concat!(env!("OUT_DIR"), "/mem_frames_ffi.rs"));
}
```

All 20 imports are safe Rust 2024 declarations with by-value arguments and results. The generated module checks size, alignment and offsets. Mapping is 64 bytes, Section 48 and Counts 40, all aligned to 8. Reuse the kernel's non-returning derp_trap and memory intrinsics. No callback into Rust is needed while holding either lock. The linear IRQ table at rank 2 encloses the rank 1 IRQ accounting lock. A count snapshot takes both in that order. Never acquire these locks from the NMI path or wait for a CPU or device while holding them.

## Coordinator sequence

1. **Initialize once.** Call `mf_configure(mask)` with a nonzero mask of all admitted translation holders, including the initiator. Up to 64 CPUs are supported. Repeating the same mask succeeds. Membership changes are refused for the lifetime of this instance. A parked CPU remains required. Zero ID and epoch return values, false and records with zero ID mean rejection or no result. An active mapping records the current epoch in tlb_gen, which starts at zero. There is no reset or serial wrap. Use nonzero process identities and prevent stale work across PID reuse.
2. **Register physical custody.** Stage the Rust owner, then call `mf_register(phys, class_pages, units)` for a contiguous exclusive run. Class sizes are 1, 16 and 512 base pages. The first two allow 4 KiB alignment. Register separate physical fragments individually. The last requires 2 MiB alignment. Zero, overlap across classes, invalid geometry and exhaustion fail. Associate the returned frame ID with that exact owner until `mf_unregister(frame)` succeeds. FREE means reusable inside the ledger. Only successful unregister authorizes removing the Rust owner from the store and returning it to Frames. Serialize this store transition with admission. Never give a live Pages lease to two independent caches.
3. **Map.** Under the native publication transaction reserve a VA and call `mf_map(pid, base_va, frame, flags)` for the whole run. `mf_lookup(id)` exposes only active records. Publish validated descriptors before exposing the VA externally. Flags are normalized read 1, write 2 and execute 4, with nonzero combinations through 7. Rust still checks canonical ranges, native alias policy and W^X. The ledger separates PIDs. A shared hardware root additionally requires the native global VA allocator to exclude cross-PID collisions. Keep the ledger reservation until native retirement succeeds, including after partial publication.
4. **Pin.** Call `mf_pin(frame)` before device handoff while a mapping or grant is active. Each successful call yields a distinct ticket. Only `mf_unpin(ticket)` after verified completion or a device fence ends that pin. A timeout alone cannot release a ticket. Retain the Rust DMA owner as well. A pinned shared block conservatively delays all its mapping receipts. `mf_quarantine` and `mf_restore` separately isolate and restore idle registered runs. For failed live transitions keep the outstanding lease and withhold the ACK or pin completion.
5. **Retire.** Quiesce publishers and users, retain each Rust owner, then remove the native descriptors and order the writes under the shared mapping transaction. Call `mf_unmap_begin(id)` or `mf_retire_process(pid)` under that serialization before issuing the corresponding shootdown. A process retirement detaches every active mapping and closes all grants owned by that PID in one pass. Its single epoch covers the batch, including a grant-only exit. Zero means no work or failure. Keep backing on any discrepancy. Lookup stops immediately, while the VA stays reserved until its receipt is consumed.
6. **Acknowledge hardware completion.** Feed `mf_shootdown_ack(cpu_mask, epoch)` from the coordinating thread after acquiring observed CPU completions. A bit certifies that CPU has covered **every** break through this epoch. Use a full flush or establish contiguous coverage. An isolated range invalidation cannot jump a gap. Translate native request IDs to ledger epochs explicitly. Duplicate ACKs are harmless. Zero, future epochs and masks including unknown CPUs are rejected. x86 lazy exclusion alone cannot authorize an ACK. Collect wake catch-up or explicitly synchronize the peer. On Arm require completed broadcast maintenance for the full participating domain. Never signal completion on partial unmap, poisoning, failed readback or timeout.
7. **Drain.** Repeatedly call `mf_pop_reclaimable()` until id is zero. Match each ID and tlb_gen to the retained retirement. A direct receipt makes its run FREE. A shared receipt releases just that view. Then drain `mf_pop_section()` until section_id is zero, including after handle close or pin completion with no new mappings. Only the section receipt makes shared backing FREE. Release the corresponding Rust reservations and references outside the metadata locks. Keep a single serialized consumer or route every returned receipt to its exact owner. Drain again after delayed ACKs and unpins.

## Sections and capacity

`mf_section_create(pid, frame, size_bytes, max_protect)` binds one free run and returns the section ID, also its first grant. `mf_section_duplicate(pid, grant, dest_pid, rights)` creates an independently closable subset grant. `mf_section_close(pid, grant)` never revokes existing views. `mf_map_view(pid, base_va, grant, offset, bytes, protect)` checks the owner, nonzero subset protection and the exact byte window. The physical offset must be page aligned. The VA covers all touched pages. Zero unused tail bytes before publication. Query by the original section ID via `mf_section_query`. Refs count open grants. Views count active aliases. Pending counts detached views awaiting pop. A zero-ref, zero-view section remains owned until its final receipt, including any pins.

At Win64 ingress retain name lookup, maximum-access open policy, inherit flags, query rights, job charges, flush and 64 KiB offset rules. Resolve zero-length-to-end requests before calling DerpL. Normalize FILE_MAP flags to the rights above. Copy views need their own private backing. The current module covers one contiguous run per section. The Rust [section allocator](../../kernel/src/win64_runtime/section.rs#L12) can construct fragmented sections, and file buffers can alias the same address. Keep these paths under their existing owner until the coordinator can represent them faithfully. Arm shared commit is currently unsupported. Avoid treating logical grants as hardware permission changes.

Each of the block, mapping, grant and pin tables holds 128 entries system-wide. Pending mappings occupy slots. Sections use block slots. Size the deployment before cutover. Fail closed on exhaustion and retain staged owners. `mf_counts(class_pages)` reports units of that class, including each shared run once. Invalid classes yield a zero record. At quiescence drain all receipts, unregister all free runs and reconcile outstanding quarantine against the Rust store. The counters cover registered runs only.

## Proof boundary

[Range admission](ranges.derp) checks half-open intervals against an arbitrary witness index. The loop invariant covers the scanned prefix and the ranking function reaches zero. The witness never changes the scan or its result. The insertion postcondition excludes overlap with every other same-owner slot. Physical admission uses one common owner. Removal clears a slot. The [counter transaction](accounting.derp) checks bounded input and output and proves the exact sum and source/destination deltas for every successful transfer. The sole writer installs successful results under the accounting lock. The [retirement code](c_abi.derp) starts with the complete active mask. Z3 proves the mask update, stale epoch preservation and the zero-wait, zero-pin precondition for consuming a pending lease. The compiler checks linearity and lock levels. These properties assume authentic publications, ACKs and pin completions. They do not prove Rust-to-ledger correspondence, all interleavings, scheduler fairness or hardware behavior.

## Verification

Run from this package directory. The final source hash list and logs are under `target/derpl-verify/mem_frames/` in the repository root. DerpL 0.26.0 and Z3 4.16.0 proved **504 VCs across 63 functions**. Formatting and checking passed. All ten tests passed under sanitizers and each Miri seed. Five compile failures matched DL3101 twice, DL3102, DL4005 and DL2001. The hosted Rust probe exercised all 20 imports, a shared section and 8,192 direct mappings. The no_std consumer compiled with warnings denied. No kernel wiring or VM qualification is included.

| Release archive | File bytes | .text | .data | .bss | Largest frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86_64, no SSE | 25,360 | 14,403 | 0 | 33,952 | 3,080 |
| aarch64 | 24,944 | 13,132 | 0 | 33,952 | 3,104 |

Both maximum frames belong to the permanent table disposer. The limit is per function. GNU size includes read-only constants in its text totals of 14,583 and 13,248. The table uses individual ELF sections.

```bash
set -euo pipefail
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$(realpath ../..)/target/derpl-verify/mem_frames"
mkdir -p "$V"/{tmp,z3,x86_64,aarch64}
export TMPDIR="$V/tmp" DERP_VERIFY_CACHE_DIR="$V/z3"
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
derp verify . --freestanding --no-alloc --target-dir "$V"
derp test . --sanitize --target-dir "$V" -o "$V/suite"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$V"
done
for f in compile_fail/*.derp; do
    log="$V/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$V" >"$log" 2>&1; then exit 1; fi
    grep "$(grep -o 'DL[0-9]\+' "$f")" "$log"
done
for arch in x86_64 aarch64; do
    flags=()
    if [ "$arch" = x86_64 ]; then flags+=(--no-sse); fi
    out="$V/$arch/libmem_frames.a"
    derp build . --freestanding --no-alloc --lib --release "${flags[@]}" \
        --target "$arch-unknown-none-elf" --target-dir "$V/$arch" -o "$out"
    llvm-size -A "$out"
    llvm-readelf --stack-sizes "$out" | sort -rn | sed -n '1,5p'
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod mem_frames { include!("ffi.rs"); }' > "$V/consumer.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$V/consumer.rs" --out-dir "$V"
```

## DerpL issues

* Verification covers entry-module bodies and imported bodies with contracts. Moving uncontracted helpers to a separate module reduced coverage. All state mutations live in the entry module, with contracts on the imported arithmetic and interval routines.
* The original transfer proof exceeded the default solver timeout. The final code checks balance at both transaction boundaries and states the exact equality directly. A helper returning bool with only a one-way implication could not establish a second call's truth in the postcondition. The equation and individual deltas now verify with the default timeout.
* Nested record field defaults triggered DL2008. Explicitly initialize the nested Section. Postconditions that referenced an already moved linear parameter triggered DL3102. The ACK theorem operates on scalar masks and the consumption precondition inspects the lease before its move.
* The linear mutex requires a disposer even for permanent statics. A panic-only disposer triggered DL5001. Moving the original large slot array during disposal generated a 22,536-byte frame and DL5004. The table now keeps record details beside compact linear slots. Only a never-configured, unused ledger satisfies the disposal precondition.
* The verifier has a separate cache setting. Its internal solver scratch uses a compiler-owned temporary directory under /tmp, independently of --target-dir. The command above redirects the persistent proof cache as well as build output. No compiler or SDK changes were made.
