# Connecting va_folio to AluminOS

This package supplies freestanding metadata and decisions. Rust retains ownership of mappings, page leases, guest memory access, frame allocation and event counters. Keep one authoritative allocator during cutover.

## Build and ABI

Add `build_derpl_crate(&derp, root, &out_dir, derp_target, no_sse, "va_folio")` beside the other packages in [kernel/build.rs](../../kernel/build.rs#L279). The existing helper builds the archive and emits a module under OUT_DIR. Include it privately in [kernel/src/derpl_bridge.rs](../../kernel/src/derpl_bridge.rs#L6) and expose typed operations to the kernel. Reuse the shared non-returning `derp_trap`, `memcpy` and `memset`. No new unsafe FFI calls are needed.

```rust
mod va_folio_ffi {
    include!(concat!(env!("OUT_DIR"), "/va_folio_ffi.rs"));
}
```

All 18 exported C functions use by-value arguments and results. The generated header is authoritative. Both targets use 64-bit size_t and 8-byte record alignment. The layout-equivalent declarations below give the C field access syntax. Rust accesses the token array directly as `batch.tokens[i]`.

```c
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint32_t status, committed;
    uint64_t base, region, bytes, ticket, zero_lo, zero_hi;
} Va;  // 56 bytes
typedef struct {
    struct { uint64_t data[16]; } tokens;
    size_t count;
    uint32_t status;
} Batch;  // 144 bytes
typedef struct { size_t small, large; uint64_t bytes; } Inventory;  // 24 bytes
typedef struct { uint64_t available, low, pressure; } Budget;  // 24 bytes

size_t vf_size_class(uint64_t bytes);
uint64_t vf_generation(void);
Va vf_alloc_fast(uint64_t epoch, size_t cpu, uint64_t bytes);
Va vf_alloc_refill(uint64_t epoch, size_t cpu, uint64_t bytes);
Va vf_register_chunk(uint64_t epoch, size_t cpu, uint64_t bytes, uint64_t base);
Va vf_heap_alloc(uint64_t epoch, size_t cpu, uint64_t bytes, uint64_t base);
uint32_t vf_heap_release(uint64_t epoch, uint64_t addr);
bool vf_finish(uint64_t ticket, bool success);
uint32_t vf_try_free_release(uint64_t epoch, uint64_t addr, uint64_t size);
uint32_t vf_try_decommit(uint64_t epoch, uint64_t addr, uint64_t size);
Va vf_try_recommit(uint64_t epoch, uint64_t addr, uint64_t size);
Va vf_try_query(uint64_t epoch, uint64_t addr);
uint32_t vf_reset_process(uint64_t epoch);
uint32_t vf_put(size_t cpu, size_t kind, uint64_t token);
Batch vf_take(size_t cpu, size_t kind);
Batch vf_drain(size_t bank, size_t kind, bool nonblocking);
Inventory vf_inventory(void);
Budget vf_budget(uint64_t total, uint64_t free, uint64_t clean, uint64_t extra);
```

## Win64

1. Capture the current epoch once when establishing the active slab owner. Zero is the initial epoch. Carry it in all work, including delayed releases. The core supports one active arena with 1,024 chunks of 2 MiB each. Give different concurrent processes independent arenas or serialize their access to this single owner. CPU indices are 0–63. Class 0–7 denotes 4096 shifted left by the class. Class 8 rejects zero and sizes above 524288. Allocations require a nonzero page multiple. Keep the existing 64 KiB minimum for guest VirtualAlloc at [win64_runtime.rs:9592–9598,9633–9644](../../kernel/src/win64_runtime.rs#L9592) to preserve guest allocation granularity.
2. In [win64_va_slab.rs:392–443](../../kernel/src/win64_va_slab.rs#L392), replace the free lists and atomics. Try `vf_alloc_fast` on the CPU's cached chunk, then `vf_alloc_refill` to search all existing chunks on a miss. For [mapped heap blocks](../../kernel/src/win64_runtime.rs#L12296), use `vf_heap_alloc` with base zero for both steps. VA status 0 succeeds, 1 means cache miss or outside arena, 2 means busy, 3 means capacity or serial exhaustion, 4 means invalid or stale. Only 1 permits trying a different allocator or a new chunk. Do not retry a stale request with a newly read epoch.
3. On refill miss, use the existing zeroed `Frames::allocate(512, 512)`, map and check the returned 2 MiB base. Reserve Rust mapping-vector space before publication. Serialize registration and teardown using the same Rust owner lock. Pass the new nonzero base to `vf_register_chunk` or `vf_heap_alloc` as appropriate. Success publishes slot zero with no ticket. Keep the mapping, or unmap on rejection. Do not pass an address supplied by the guest as a new chunk.
4. For every successful result with a nonzero ticket, retain the mapping and zero the indicated 4 KiB pages starting at `region`. Bit i of `zero_lo` covers page i, bit i of `zero_hi` covers page 64+i. Validate that each write falls inside `bytes` and the pinned mapping. Perform the writes outside DerpL locks. Call `vf_finish(ticket, true)` exactly once before publishing the allocation, even for an empty mask. Abort with false on any failure. A false return from finish rejects a missing or consumed ticket. Abort restores the previous commitment or releases a provisional allocation. The table permits 128 simultaneous tickets.
5. Pass the original release size from [VirtualFree](../../kernel/src/win64_runtime.rs#L10095) and validate its flags before dispatch. Release requires the exact allocation base and size zero. Use `vf_heap_release` exclusively for [HeapBacking::Slab](../../kernel/src/win64_runtime.rs#L1921). Decommit accepts a nonempty in-reservation byte range and covers both touched endpoints. Recommit needs the page-rounded range from [allocation_range](../../personality/win64/src/abi.rs#L632). Neither operation accepts class padding. Physical huge-page permissions remain Rust's responsibility.
6. Replace the old prefix tuple at [VirtualQuery](../../kernel/src/win64_runtime.rs#L15269). On query success, `base` is AllocationBase, `region` is the queried page and `bytes` extends forward to the next state transition or reservation end. Map `committed == 1` to MEM_COMMIT and PAGE_READWRITE, zero to MEM_RESERVE and no current protection. Writability and protection checks must require a committed run covering the entire checked range. A query provides no pin for subsequent I/O.
7. For [process teardown](../../kernel/src/win64_runtime.rs#L2773), close admission and quiesce consumers, including heap blocks and pending zero writers. Under the mapping owner lock call `vf_reset_process(epoch)`. On busy, release the lock, finish outstanding work and retry. On success detach exactly that mapping generation, then unmap outside the lock. Never unmap on failure. Epoch and ticket IDs increase without wrapping. An old address paired with the old epoch fails even after the same VA is remapped.

## Folios

* Replace CPU_SLOTS and SHARD_SLOTS in [kernel/src/folio_pool.rs](../../kernel/src/folio_pool.rs#L68) with one Rust-owned fixed store of 8,192 optional Pages entries. Use a nonzero token `(generation << 13) | index`, with a strictly increasing generation on every publication of that index. Retire on exhaustion. This is an opaque handle, never a physical address. Each entry must carry its kind, exact token and exclusive Pages lease. Keep [is_valid_page_block](../../services/filesystem/src/folio_pool.rs#L97) including the permitted 4 KiB-aligned fallback for large blocks. Kind 0 is 4 KiB and kind 1 is 64 KiB.
* On [free](../../kernel/src/folio_pool.rs#L404), first install the lease in the store and release its lock. Then call `vf_put`. Status 0 means accepted locally, 1 accepted after a spill, 3 full and 4 invalid or duplicate. Only 0 and 1 transfer custody. On failure reclaim only the exact newly staged entry and drop it outside locks. Count each actual frame return. Never reclaim another live entry on an invalid handle. Do not reuse a store slot until Rust has consumed its last returned token. If staging is full, return the original Pages directly.
* On [pop](../../kernel/src/folio_pool.rs#L316), call `vf_take`. Count 1 returns a token, status 0 for a local hit or 1 for a shard refill. Resolve the matching token and kind once by taking the Rust option. Treat any mismatch as an ownership error. Count 0 with status 0 is a miss. Allocate fresh frames via the existing `alloc_from_frames`. Preserve zero-on-reuse for ordinary allocation. Permit recycled bytes for DMA only when the caller overwrites the entire exposed span before publication.
* For [drain and try_drain](../../kernel/src/folio_pool.rs#L161), iterate banks 0–63 for CPU magazines and 64–71 for shards, both kinds. Each successful call yields up to 16 small or 4 large IDs in the prefix of Batch. Resolve and release every returned ID before requesting another batch. Status 2 means contention in nonblocking mode and 4 invalid input. Skip a busy bank during pressure reclaim. Limit a pressure pass to four calls per bank and kind. Ensure the Rust store can also be accessed without blocking or losing detached IDs in this path. One option is to take its try-lock before nonblocking drain, remove the returned entries while held, unlock, then drop them. No DerpL path calls back into Rust. At shutdown stop producers, drain to empty, verify the inventory and the Rust store, and keep the independent MEGA_POOL drain.
* Use `vf_inventory` for coherent cached counts and bytes. Maximum inventory is 4,608 small plus 1,152 large blocks, or 90 MiB. Keep event counters in Rust. `vf_budget` implements [memory_budget](../../kernel/src/folio_pool.rs#L113) with available bytes capped at total after adding clean reclaimable bytes. Its pressure policy matches [va_cache_has_headroom](../../kernel/src/win64_runtime.rs#L1570) and [Linux](../../kernel/src/linux_runtime.rs#L2917). Low is total divided by four. Pressure is 1 when free after saturating subtraction of extra is at or below low. Pass physical free separately from reclaimable bytes.

## Verification

Run from this directory. Generated output belongs in the ignored target directory.

```bash
export PATH=/home/crab/Projects/DerpL/bin:$PATH
export DERP_STD_DIR=/home/crab/Projects/DerpL/std
T="$(realpath ../..)/target/derpl-verify/va_folio"
mkdir -p "$T"/{x86_64,aarch64}
derp fmt --check .
derp fmt --check compile_fail/*.derp
derp check . --target-dir "$T"
derp verify . --target-dir "$T"
derp test . --sanitize --target-dir "$T"
for seed in 1 7 42; do
    derp miri --test . --schedule-seed "$seed" --target-dir "$T"
done
for f in compile_fail/*.derp; do
    log="$T/$(basename "$f").log"
    if derp check "$f" -I . --target-dir "$T" >"$log" 2>&1; then exit 1; fi
    grep "$(grep -o 'DL[0-9]\+' "$f")" "$log" || exit 1
done
derp build . --freestanding --no-alloc --lib --release --no-sse --target x86_64-unknown-none-elf --target-dir "$T/x86_64" -o "$T/x86_64/libva_folio.a"
derp build . --freestanding --no-alloc --lib --release --target aarch64-unknown-none-elf --target-dir "$T/aarch64" -o "$T/aarch64/libva_folio.a"
for a in "$T"/*/libva_folio.a; do
    size "$a"
    llvm-readelf --stack-sizes "$a" | sort -rn | head
done
derp emit-rust-ffi . --module --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.rs"
derp emit-h . --freestanding --no-alloc --target-dir "$T" -o "$T/ffi.h"
printf '%s\n' '#![no_std]' 'pub mod va_folio { include!("ffi.rs"); }' > "$T/consumer.rs"
rustc --edition 2024 -D warnings --crate-type rlib "$T/consumer.rs" --out-dir "$T"
```

Z3 proved 333 generated conditions across 42 functions. Thirteen tests passed under sanitizers and on each Miri seed. Four negative checks rejected lost folio and batch leases (DL3101), double move (DL3102) and inversion (DL4005). All 18 Rust imports are safe. Host C and Rust consumers linked and ran against a separate hosted library. The Rust probe admitted 1,024 chunks and drained all 5,760 distinct tokens at capacity. The source and outputs are in `target/derpl-verify/va_folio/`.

| Release target | Archive bytes | text | data | bss | Largest frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86_64 | 29,066 | 16,684 | 0 | 1,046,776 | vf_drain 1,736 |
| aarch64 | 26,650 | 13,904 | 0 | 1,046,776 | vf_drain 1,616 |

Lock ranks descend from magazine 4 to shard 3 to ledger 2, and independently from VA cache 2 to table 1. The SDK saves and restores local IRQ state on both successful and failed lock attempts. The stack limit is per frame. A single-method impl carries its method's stack annotation. Z3 covers generated obligations including arithmetic, bounds and loop contracts. Linear ownership and lock ordering are compiler checks. Hosted tests exercise representative schedules. Physical aliasing, Rust ownership, guest permission enforcement, interrupt hardware and all possible interleavings remain outside those proofs. After Rust integration validate the same revision through the ordinary Mind and available Spark workflows, including host validation and clean shutdown.
