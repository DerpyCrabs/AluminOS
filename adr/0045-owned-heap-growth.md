# ADR-0045: Explicit growth of the global heap from retained owned RAM

Status: implemented; host behavior and actual x86 freestanding link verified.
Parent integration, policy registration, independent review and guest acceptance
remain separate. Supersedes ADR0008's fixed-capacity restriction, preserving its
initialization and execution contracts.

## Need and decision

The measured Fontdue requirement is 19,011,464 bytes, exceeding the 8 MiB image
arena. Keep that arena unchanged and extend the same `BootstrapHeap` GlobalAlloc
with disjoint regions acquired through authentic `Frames`. A first explicit
32 MiB addition permits a single allocation of that measured size; the parent
chooses 32 or 64 MiB according to available RAM and other consumers. This is
capacity evidence, not a claim that Fontdue or Ladybird has run successfully.

Each region has a full-size occupancy bitmap, with the existing 16-byte units,
aligned first-fit allocation and implicit bidirectional coalescence on free.
Allocation searches the bootstrap arena and then published regions; deallocation
routes by the pointer's containing region. Default zeroed/realloc remain valid,
including failed realloc preserving the original allocation. Regions do not merge
across virtual gaps, and individual allocations cannot span regions. The explicit
limit is 64 additional region descriptors; reaching it returns `Capacity`, without
truncation or replacing live storage. Total capacity uses checked addition.
Regions are nonzero 4096-byte multiples, at most isize::MAX bytes, with checked
nonnull, page-aligned, nonwrapping addresses. Publication rejects overlap with
the entire bootstrap allocator object or any existing dynamic region.

This remains a linear bitmap allocator: metadata is one bit per 16 bytes
(256 KiB for 32 MiB on the current 64-bit targets), and search/mark costs scale
with region size. Physical contiguity is required per `Frames::allocate` call;
fragmentation can reject a large request even if total free RAM is sufficient.
Multiple disjoint leases allow further growth, but this is not a claim of browser
allocator performance or sufficient physical capacity on every machine.

## Authentic ownership and publication

`heap_growth::grow(&'static BootstrapHeap, &'static Frames, bytes)` is the trusted
unsafe adapter. The Frames reference is borrowed from the actual permanently
retained FrameOwner; no numeric constructor or lifetime cast is used. Its existing
lease acquisition validates retained normal WB RW/NX HHDM backing and initializes
the pages. The adapter derives the pointer from `Pages::as_bytes_mut`, ends that
borrow, and never accesses the page slice again.

Owner storage (`Vec<Pages<'static>>` with one reserved element) and the region's
bitmap are allocated fallibly from the existing heap, outside its lock. The
prepared descriptor contains the original pointer, length, and fully initialized
bitmap. Under the Acquire/Release lock, `publish` checks readiness, overlaps and
capacity, then moves the descriptor into a vacant slot. No allocations or drops
of allocated metadata occur under this lock. On rejection, the pending bitmap
is dropped only after lock release; the adapter then drops its authentic Pages
lease normally. On success, `mem::forget` retains the actual Pages token and its
vector storage permanently. Between publication and forget there is no callback,
allocation, fallible operation or unwind point. No dynamic region removal API
exists, so live client allocations never outlive their backing lease.

`Region::prepare` is pure allocator preparation, not an ownership grant. Its
numeric validation is safely host-testable. Only unsafe publication grants
allocator access, requiring authentic ownership from the adapter (or permanently
retained host allocations in tests). Negative tests pass numeric overlaps only
to rejection paths; they do not mint Frames, Pages or Active owners.

Both setup and later allocation retain the existing sole-CPU, masked-bootstrap
execution contract: no ISR/fault allocation, SMP consumers, allocator reentrancy
or growth inside a mutable Host callback. The metadata lock does not establish
an IRQ/SMP protocol. Growth is an explicit parent call, never a recursive OOM
callback. Unmasked runtime allocation remains a separate review obligation.

## Parent integration and accounting

Keep early `HEAP.init` in place for ACPI and other bootstrap consumers. Add the
module and call immediately after the static FrameOwner split, before font work:

```rust
mod heap_growth;
// resources is the existing permanently leaked authentic FrameOwner.
let (frames, active) = resources.split();
// SAFETY: sole CPU, interrupts masked, outside Host/allocator callbacks;
// authentic static Frames and its verified mappings remain retained.
unsafe { heap_growth::grow(&HEAP, frames, 32 * 1024 * 1024) }
    .expect("owned heap growth");
```

`init`, `arena_virtual_extent`, `used_bytes`, and GlobalAlloc interfaces remain.
`capacity_bytes` reports total published capacity (zero before init). `used_bytes`
counts rounded live allocations across all regions. In production, permanent
bitmap/owner allocations are included because they use this global allocator.
Take recovery baselines after growth; the original pre-growth component smoke
retains its old accounting. Host tests allocate preparation metadata through the
host allocator and therefore test client accounting separately. Growth bookkeeping
is intentionally never reclaimed; client frees and component unwinds still recover
their allocation bytes. Low-VA libc/GC mapping, virtual placement and mapping
ownership remain separate work; these HHDM-backed regions do not implement them.

## Unsafe ceilings and evidence

Exact masked keyword counts, for the parent-owned policy file:

- `kernel/src/heap.rs`: **7**, existing six plus unsafe publication.
- `kernel/src/heap_growth.rs`: **2**, unsafe adapter entry and publication call.
- `tests/heap/tests.rs`: **13**, existing seven plus host backing allocation,
  four growth test blocks and the unwind allocation guard's Drop block.
- `tests/heap/freestanding.rs`: **0**, unchanged.

2026-10-26, Spark 2, isolated `/tmp/aluminos-heap.uvbu5WsA`:

1. New source tests compiled against the old heap failed with 19 missing-API
   errors (`Region`, `GrowError`, `publish`, `capacity_bytes`, `MAX_REGIONS`).
2. After implementation, nine focused tests passed; after adding the unwind
   recovery case, **10 passed, 0 failed**, 0.07 s with at most eight test threads.
   Coverage includes original bootstrap init/exhaustion behavior; two concurrent
   19,011,464-byte allocations in separate 32 MiB regions; writes/nonoverlap;
   aligned allocation, free and bidirectional coalescence; zeroed/realloc;
   null/misaligned/zero/oversized/wrapping bounds; duplicate/bootstrap overlap;
   explicit 64-region exhaustion; failed realloc preserving bytes; unwinding
   returning to baseline and fresh allocation after recovery.
3. `tests/heap/link-fixture.py` added only the proposed parent hook to the isolated
   copy. The actual kernel, real Frames/Pages/Active, and growth adapter linked
   for `x86_64-unknown-none`, release, core+alloc build-std, eight build jobs.
   Link completed in 10.15 s. ELF inspection confirms a statically linked x86-64
   executable. Full build log: `tests/heap/evidence/x86-link.log`.

No guest, ARM, local build/test, additional agent, or commit was used. These checks
prove host allocator behavior and actual freestanding linkage, not mapping or
IRQ correctness in a booted guest. Reproduction and artifact hashes are recorded
in `tests/heap/README.md` and `tests/heap/evidence/README.md`.

## 2026-10-26 font-completion blocker: word-aware exact first fit

The first x86 text guest reported FONT begin at 565,472 used bytes after an
actual 40 MiB heap publication, but did not report FONT loaded before its 120 s
timeout. A focused native-host reproduction confirmed an allocator bottleneck;
capacity alone did not resolve font parsing. The frozen guest artifact was not
modified or rerun by this implementation task.

Measured on Spark 2 (`spark-a862`), isolated
`/tmp/aluminos-heap-scan.il3LMULG`, rustc 1.101.0-nightly
`76456a688` (2026-10-25), native aarch64 Linux host, release, eight build jobs:

- Actual original allocator + Fontdue 0.9.5, embedded DejaVuSans:
  **97,393 ms**, **49,392,274,445 search bitmap reads**,
  **49,334,563,371 candidate iterations**.
- Word-aware allocator, same workload:
  **733 ms**, **863,633,566 search bitmap reads**,
  **16,294,247 candidate iterations**.
- Without counter instrumentation: original **97,295 ms**, changed **696 ms**.
  This cross-check excludes instrumentation as the cause of the slowdown.
- Every run made **175,174 allocations**, loaded **6,253 glyphs**, retained
  **19,011,488 rounded client bytes**, and returned to **zero** on font drop.
  Font source bytes and growth metadata were system-allocated before activation;
  no host backing was passed through fabricated Frames/Pages authority.
  Fontdue's hash-set glyph iteration can change allocation order between
  processes; diagnostic allocation hashes are not asserted equal.

Replace per-unit occupied/free scans with masked word searches using trailing
zeros, and mark/clear full or partial words with masks. Search still starts at
zero for each region, in the original region order. Skipping occupied units
cannot skip a possible first fit; alignment remains based on the absolute
address. A collision still excludes all starts through that occupied unit.
There is no cursor, free-list, additional metadata, or free-range invalidation
protocol. Exact first-fit, coalescing, exhaustion, zero-size rounding, and API
contracts remain unchanged. Highly fragmented searches remain linear; this is
not a general-purpose allocator redesign.

Red-before/green-after verification, all native host only:

- Occupied-prefix work regression: original **524,225** bitmap reads fails the
  **8,194** bound; changed passes. Free-run work regression: original **524,288**
  reads fails the same bound; changed passes. Neither test asserts wall time.
- Independent unit-at-a-time first-fit oracle: **120,000** deterministic steps,
  comparing every returned offset and entire bitmap after allocations/frees,
  across eight capacities (including partial words), three bases, alignment,
  fragmentation and exhaustion. Passed before and after.
- Partial/full-word marking checks preserve neighboring bits across 25,026
  start/count pairs, then restore the original bitmap. Passed after.
- Existing public allocator tests: **10 passed, 0 failed** (0.02 s). The three
  new focused checks passed (two initial checks plus the added free-run check).

Production `heap.rs` retains its **7** masked unsafe keywords; no new unsafe
code or ownership/execution contract changes. The host-only benchmark wrapper
has **8** unsafe keywords for GlobalAlloc delegation and retained host backing;
the new scan tests and fixture instrumentation have **0**. Existing test counts
are unchanged. No policy file was edited.

Reproduction and raw logs are in `tests/heap/README.md` and
`tests/heap/evidence/scan/`; `allocator-change.patch` records only this allocator
optimization against the pre-existing grown heap. No local build/test, ARM
freestanding target, QEMU, x86 compile, agent, commit, or unrelated source change
was performed. Parent-owned x86 guest acceptance and independent review remain
required; native host completion does not claim guest completion.
