# ADR-0008: Bounded permanently retained bootstrap heap

Status: accepted for bounded bootstrap use after safety review and filesystem
smoke on both guests; see `audits/2026-10-26-memory-filesystem-acceptance.md`.
IRQ/SMP and component heap ownership remain separate requirements.

The immediate filesystem consumer needs allocation and deallocation after owned
page-table takeover. Use a fixed 8 MiB, 4096-byte-aligned image-backed arena with
16-byte allocation units and an out-of-band 64 KiB occupancy bitmap. A first-fit
search finds aligned contiguous runs; freeing the original layout clears its
rounded run. Adjacent free runs thereby coalesce without pointer metadata or
special merge ordering. Internal rounding costs at most 15 bytes per allocation.
Search/mark time is bounded by arena size but linear; this is a small bootstrap
allocator, not a general runtime performance policy. Fragmentation can cause OOM
before all bytes are occupied. Large alignments are honored when a matching run
fits. Checked arithmetic and capacity checks return null on exhaustion.

## Integration contract

```rust
#[global_allocator]
static HEAP: heap::BootstrapHeap = heap::BootstrapHeap::new();
// After successful takeover, retaining the authentic Active owner:
unsafe { HEAP.init(image.virtual_start, image.virtual_end) }.expect("heap init");
```

`arena_virtual_extent()` supplies numeric arena bounds for inspection, not an
ownership capability. `init` additionally checks that the complete allocator
object, including metadata, lies inside the supplied image bounds. It takes a
static receiver, permanently fixing its location. A failed attempt also consumes
initialization. Before successful init, allocations return null. The caller owns
OOM handling; no formatting/logging/allocation occurs inside allocator methods.
Default GlobalAlloc zeroed/realloc behavior is supported.

The unsafe initializer consumes the caller's proof obligation, not an Active
value: both architecture-specific Active owners must stay retained by the kernel.
As with boot_store::take, numeric coverage alone is not physical ownership proof.
The image bounds must be authentic validated boot/takeover evidence; all arena
and metadata backing must remain exclusively reserved, normal WB, RW/NX, at its
original virtual address forever. No access through another physical/virtual
alias or Rust arena reference is permitted. Only returned live allocations may
access their bytes. No physical-address constructor or safe initialization API
can grant this authority. No drop path releases image backing or resets init.

Metadata references are private and disjoint from the UnsafeCell arena. Returned
pointers retain the arena pointer's provenance via pointer arithmetic. The bitmap
contains no client pointers or references. GlobalAlloc's caller must supply the
original layout and a live pointer to dealloc, as required by that trait.

An AtomicBool lock uses Acquire on successful acquisition and Release on unlock,
including initialization publication. This is architecture-neutral synchronization,
not an IRQ/SMP readiness claim. Bootstrap interrupts must remain masked and no
handler, fault path, or secondary CPU may allocate/reenter. IRQ-safe execution,
SMP consumers and component crash/unwind ownership are explicit blockers before
those consumers are introduced. This tranche grants no ledger-expiry waiver and
does not complete component resource accounting or failure isolation.

## Exact unsafe ceiling and evidence

`kernel/src/heap.rs`: **6** unsafe keywords: Sync impl, unsafe init function,
one private metadata dereference block, GlobalAlloc impl, alloc and dealloc
trait methods. There is no assembly, architecture cfg, or dependency.
`tests/heap/tests.rs`: **7** unsafe blocks (host init helper and six tests).
`tests/heap/freestanding.rs`: **0**. Parent owns policy/budget registration and
independent safety inspection; these counts are exact, not reserves.

2026-10-26, Spark2 only, isolated `/tmp/aluminos-heap-MArFkP`: six host tests
passed (0.05 s), covering no allocation before init, one-shot failure, range
validation, alignment/nonoverlap and byte preservation, reuse, bidirectional
coalescing, full exhaustion, oversized requests, zeroed allocation and realloc.
The same production module compiled with a global allocator declaration for
`aarch64-unknown-none` and `x86_64-unknown-none`, edition 2024, no_std,
`deny(unsafe_op_in_unsafe_fn)`. No local/Spark1 tests or QEMU were run. This is
module-level compile evidence; full kernel linkage and filesystem guest smoke
belong to the parent integration task. Reproduction: tests/heap/README.md.
