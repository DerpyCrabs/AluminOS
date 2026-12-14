# Win64 heap slab integration

This package owns the registry and slot transitions for one active process arena. Rust owns mappings, slice and thread routing, process and heap identity, copy and zero operations, and quiescence. No kernel changes are included here.

## Coordinator wiring

Add `"win64_heap_slab"` to `DERPL_CRATES` in [kernel/build.rs](../../kernel/build.rs). The existing builder selects the target, disables SSE on x86_64, emits the module and links the archive. Reuse `derp_trap`, `memcpy` and `memset`. Include the generated module privately in [derpl_bridge.rs](../../kernel/src/derpl_bridge.rs) and expose typed calls for the 13 safe imports.

```rust
mod win64_heap_slab_ffi {
    include!(concat!(env!("OUT_DIR"), "/win64_heap_slab_ffi.rs"));
}
```

[The ABI](c_abi.derp) takes integer addresses by value and never touches guest memory. Both targets have 64-bit size_t. Chunk and page IDs are nonzero u64 serials shared across generations. Zero signals rejection or a miss. Keep IDs in kernel-owned records. The serial never wraps. The initial epoch is zero.

1. Capture `wh_generation()` when admitting a process. Serialize mapping publication and teardown. At [refill_chunk](../../kernel/src/win64_heap.rs#L659), reserve Rust owner storage and verify a zeroed 2 MiB mapping before `wh_chunk_register(epoch, base)`. Save the returned chunk ID or roll back the mapping on failure. `wh_chunk_lookup(addr)` returns the current ID for any byte in a registered chunk. Membership alone never authorizes a guest access.
2. Use `wh_size_class(bytes)` for the index, including class 0 for zero bytes. Sentinel 32 means oversized. In [try_alloc_teb](../../kernel/src/win64_heap.rs#L378), claim each fresh extent with `wh_subpage_claim(chunk, addr, cls)` before advancing a trusted cursor. Include padding recycled as class 26. Classes 0–26 use one 16 KiB page each. Classes 27–31 use 2, 4, 8, 16 or 32 pages with a single head. Save the page ID with the head, expected class and owner. Keep the 256 KiB slice policy in Rust.
3. For each fresh or reused candidate call `wh_slot_alloc(page, addr)` before touching the payload. On free, call `wh_slot_free(page, addr)` once before publishing to a local or remote queue. Both return a 16-byte `Update { ok, subpage_empty, live_count }`. Only success permits a transfer. Only the last successful free reports empty. Quarantine blocks both reuse and duplicate free. After exclusive removal from the queue, call `wh_slot_recycle(page, addr)` once, then allocate. Retire on a failed ownership check. Keep queue links out of guest bytes. A page ID cannot distinguish two successive allocations of the same address within that page. Drain delayed references before recycling.
4. Use `wh_validate_ptr(addr)` for exact live starts before size, non-null validation and realloc. Its 40-byte `Pointer { valid, size_class, slot_size, chunk_base, slot_index }` is all zero on rejection. Index is relative to the head, starting at zero. Size is usable class capacity. Preserve requested lengths, heap identity and pins separately. For asynchronous access, `wh_contains_range(epoch, addr, len)` allows interior bytes within a single live slot. Hold ownership through the actual I/O. Query results are snapshots. A stale bare address can alias a newly allocated slot. Do not retry a rejected slab address through an inline header. See [the audit](AUDIT.md) for all affected consumers.
5. On thread exit detach private lists and return validated, uncarved suffixes. Remove cached references before `wh_subpage_release(page, head)`, which requires zero live slots and clears quarantine. `wh_chunk_retire(chunk, base)` requires no claims. On process exit stop all producers, users and outstanding copies. Call `wh_reset_process(epoch)` under mapping-owner exclusion. Success consumes outstanding leases, clears metadata and advances the epoch. Only then detach and unmap the corresponding mappings. Never refresh a stale request with a newer epoch. Concurrent process arenas need independent registries.

The linear directory lock has rank 2 and nests the rank 1 bitmap lock. Both mask local interrupts. This serializes the former TEB fast path and keeps IRQs masked during reset, which can visit all 131,072 subpages. Measure contention, IRQ latency and the static memory cost during integration. Validate the same wired revision on Mind and an available Spark through normal startup, a Win64 allocation workload, host validation and shutdown.

## Verification

DerpL 0.26.0 proved **403 VCs across 35 functions** in the freestanding package. Separate module-root runs proved 408 across 44 for the registry and 247 across 16 for live slots. These counts overlap. The verifier checks entry bodies and imported contracts. Proofs cover class intervals and widths, aligned chunk separation, extent and index bounds, bitmap bit changes, count conservation and the last-free condition. Linear moves and lock order are compiler checks. Global hash reachability, bitmap population across arbitrary histories, external mapping lifetimes, scheduler fairness and hardware IRQ behavior are outside these claims.

Nine tests passed with sanitizers and on each Miri seed. Five negative cases matched DL3101, DL3102 and DL4005. The generated Rust module compiled under no_std with warnings denied. A separate hosted Rust probe compared all 524,290 requests from 0 through 524,289 against the Rust table, held 131,072 claims across all 1,024 chunks, reset and reused the arena. Its source, logs and outputs are in `target/derpl-verify/win64_heap_slab/`.

| Release target | Archive bytes | Text | Data | BSS | Largest frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86_64 without SSE | 22,640 | 13,717 | 0 | 37,946,400 | 296 |
| aarch64 | 21,552 | 11,684 | 0 | 37,946,400 | 320 |

The two full bitmaps account for 32 MiB of BSS. The 4,096-byte stack limit applies per frame. Run from this directory.

```bash
set -e
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
V="$(realpath ../..)/target/derpl-verify/win64_heap_slab"
export TMPDIR="$V/tmp"
mkdir -p "$V"/{tmp,x86_64,aarch64}
derp fmt --check *.derp compile_fail/*.derp
derp check . --target-dir "$V"
for source in . registry.derp live.derp; do
    derp verify "$source" --freestanding --no-alloc --target-dir "$V"
done
derp test . --sanitize --target-dir "$V"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$V"
done
for f in compile_fail/*.derp; do
    log="$V/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$V" >"$log" 2>&1; then exit 1; fi
    grep "$(grep -o 'DL[0-9]\+' "$f")" "$log"
done
derp build . --freestanding --no-alloc --release --lib --no-sse --target x86_64-unknown-none-elf --target-dir "$V/x86_64" -o "$V/x86_64/libwin64_heap_slab.a"
derp build . --freestanding --no-alloc --release --lib --target aarch64-unknown-none-elf --target-dir "$V/aarch64" -o "$V/aarch64/libwin64_heap_slab.a"
for a in "$V"/{x86_64,aarch64}/*.a; do
    size "$a"
    llvm-readelf --stack-sizes "$a" | sort -rn | head
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$V" -o "$V/ffi.rs"
printf '%s\n' '#![no_std]' 'pub mod wh { include!("ffi.rs"); }' > "$V/consumer.rs"
rustc --edition 2024 --crate-type rlib -D warnings "$V/consumer.rs" --out-dir "$V"
```

## DerpL issues

- Using 32 early returns with the per-class postconditions kept the verifier busy generating conditions for over a minute before solving the first class body. Single-return branches preserve the exact postconditions and complete promptly.
- In the caller SMT for `legal_base`, a postcondition containing `u64.MAX - CHUNK` lost its modular implication. Using the equivalent named literal `MAX_START` restored it. The caller still proves the original subtraction bound.
- The verifier analyzes mutex closures independently. Bounds checks on captured indices must be inside the callback to justify indexing. The decreases expression for probing needs a local copy of the constant limit.
- The SDK requires a consuming disposer for a permanent linear mutex payload. The disposer consumes both arrays by move. Normal teardown drains them in place. No compiler or standard library modifications or project trust blocks were needed.
