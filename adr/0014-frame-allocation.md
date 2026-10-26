# ADR 0014: bounded numeric frame allocation

Status: accepted bounded single-CPU frame ownership and allocation on both targets.
See [independent review](../audits/2026-10-26-frame-owner.md) and
[runtime evidence](../audits/2026-10-26-frame-runtime.md). Runtime mappings, DMA,
SMP and the growable browser heap remain separate work.

## Decision

`kernel/memory/src/frames.rs` implements a safe, architecture-independent numeric
allocator using the existing 4 KiB `PhysRange` contract. It is `no_std` compatible,
forbids unsafe code, has no dependencies, and performs no heap allocation.
`NumericFramePool<N>::new(usable, reserved)` takes disjoint usable ranges in any
order and subtracts the union of all explicit reservations. Reservations can
overlap and extend outside usable RAM. Inputs are already checked, aligned,
nonempty half-open ranges. Overlapping usable inputs are rejected. Construction
counts the final coalesced free extents, rejects capacity overflow, and never
silently truncates input. There is no post-construction reservation API.

`allocate(pages, alignment_pages)` requires nonzero pages and a power-of-two page
alignment. Size/alignment conversion is checked. Search skips ranges whose
alignment or endpoint cannot fit, and tries later ranges when metadata prevents
an otherwise fitting split. `OutOfMemory` means no geometric fit; `Capacity`
means a geometric fit exists but none fits the metadata bound. Every failure
leaves the pool unchanged.

The pool contains a private `RefCell` and is not `Sync`. A non-cloneable
`FrameLease<'a, N>` borrows the pool shared, so multiple allocations coexist.
Private fields prevent safe forged leases. Only numeric range copies escape;
there are no metadata references, public RefCell guards, callbacks, raw mapped
pointers, DMA address producers, or free-by-number operations.

## Infallible return with bounded metadata

N bounds the total sorted partition of free **and occupied** extents, not pages.
Allocation retains one occupied entry for its lease and preflights the zero,
one, or two extra entries required for free prefix/suffix splits before mutation.
A live lease always has exactly one occupied entry, even when other operations
shift indices. Drop finds that entry by its private exact range, marks it free,
and coalesces adjacent free entries. It never inserts metadata, allocates, or
performs address arithmetic. Thus it cannot exhaust capacity; coalescing only
reduces the entry count. The RefCell borrow cannot conflict through safe public
use: operations release their guards before returning, invoke no user code,
and export no guards. All indices remain within the initialized prefix bounded
by N. Drop therefore has no fallible return or panic path under these invariants.

`retain(self)` consumes a lease without freeing its occupied entry and returns
only its numeric range. It has no inverse. Forgetting a lease has the same
conservative retention effect. Dropping the entire numeric pool does not reclaim
or access physical memory. Permanent boot reservations are omitted entirely from
the partition and can never be issued. Retention is permanent within that pool;
a separately constructed numeric pool is not global ownership authority.

The deliberate tradeoff is that metadata may run out before RAM does. Tracking
occupied extents is a small, auditable way to guarantee safe Drop without a
second return-capacity counter or an unbounded free list.

## Remaining trusted work

This public constructor is numeric bookkeeping only, just like the boot mapping
manifest. Two independently constructed pools may describe the same numbers.
A future native boot adapter must acquire authentic Limine usable-memory evidence
exactly once and keep the resulting owner unique. It must validate map provenance,
lengths, overflow, alignment and disjointness, and explicitly exclude every live
reservation before allocation: kernel image/BSS, boot and transition tables,
boot stacks, retained bootloader data, modules, firmware/ACPI backing, framebuffer
and device ranges. Reclaimable bootloader memory is not automatically usable.
Any rounding policy belongs in that adapter and must never include partial or
reserved pages. The existing once-only boot-store arenas remain retained; this
allocator does not replace their access contracts or establish authority to write
them. A safe physical-access API must require that authentic owner, not merely
an arbitrary numeric pool or lease.

A low-VA mapper still needs reserved virtual ranges, verified physical ownership,
architecture-specific table/activation integration, correct Normal/WB attributes,
W^X and alias checks, canonical address/geometry validation, and zeroing through
a trusted mapping before publishing heap memory. It must keep leases alive for
all mappings and prevent frame reuse until unmapping, TLB invalidation and any
CPU/device use have completed. DMA additionally needs a device/IOMMU mapping
contract and its own DMA-domain address producer; physical numbers are not DMA
addresses. None of these requirements is implemented by this change. Real boot
page allocation, browser heap backing and DMA remain future integration work.

## Verification

Focused host tests cover multiple live disjoint leases, alignment, holes and
reservation unions, exhaustion without mutation, reuse/coalescing, all 24 return
orders at full metadata capacity, zero-capacity/overlap construction, metadata
preflight and later-fit selection, retention, and arithmetic limits. Tests use a
path import until the parent exports the module. Verification runs only in an
isolated Spark 3 snapshot, with a snapshot-only library export for both
`aarch64-unknown-none` and `x86_64-unknown-none` compile checks; no local build,
Spark 1 work, VM execution, or physical-memory behavior is claimed.

## Follow-up: trusted boot frame owner

`kernel/src/frame_owner.rs` adds the actual acquisition boundary around the
numeric pool. Its `unsafe FrameOwner::acquire(active, hhdm, image, entries)`
consumes the real architecture `Active` and a global one-shot CAS before any
validation; failure does not reopen acquisition. The caller must supply the
unchanged authentic Limine map, image and HHDM for that Active, on the sole CPU
with interrupts masked, after initialization of the retained bootstrap heap.
Every usable byte outside the image must be unowned and free of existing Rust,
stack, table, heap, firmware or DMA users. Numeric input alone is never sufficient.

The adapter validates at most 256 disjoint checked map entries and admits only
exact Limine USABLE entries. Every other type, including bootloader reclaimable,
firmware, modules, framebuffer, device and unknown entries, stays excluded.
The complete linked image is explicitly removed even if reported USABLE, before
RW coverage is checked, preserving its RO text/rodata aliases. Classification
uses temporary fallibly reserved vectors on the already initialized heap;
there are at most 257 usable fragments after removing one contiguous image.
Allocation and lease return themselves still perform no heap allocation.

Every candidate's HHDM layout is checked for alignment, non-null start, endpoint
arithmetic, usize representation and the Rust slice isize length bound. Each
entire remaining range must pass the real Active's immutable, actual-root-verified
manifest predicate for exact linear Normal RW/NX coverage. These checks are
necessary but do not replace the unsafe provenance/exclusivity obligations.
Only after all ranges pass is the private `Frames` authority constructed around
`NumericFramePool<512>`. Neither the numeric helpers nor a public arbitrary-address
constructor can mint Frames or Pages.

FrameOwner retains Frames and Active by value in separate private fields.
`split(&mut self) -> (&Frames, &mut Active)` lends disjoint resources so allocation
can coexist with the existing mutable display claim without changing its lifetime
contract. Pages borrows the pool inside Frames, thereby preventing the owner from
being dropped while leases exist. The current takeover mappings and table storage
are permanent. Every future safe Active mapping API must preserve all RAM backing
live leases: returning `&mut Active` must never permit unmapping, remapping,
changing permissions/cache attributes, or releasing that storage underneath
Frames. Any future reclamation design must encode this restriction before adding
such operations; retaining a numeric manifest alone would not suffice.

`Frames::allocate` first obtains a unique numeric lease, checks its backing, and
zeros every owned byte through the trusted HHDM before returning a non-cloneable
`Pages`. `as_bytes` and `as_bytes_mut` expose initialized slices with lifetimes
bounded by the Pages borrow; exclusive mutable access and the lease lifetime
prevent aliases or reuse while a slice is live. Dropping Pages returns the lease;
there is no raw pointer, DMA address or runtime unmap API. This is real RAM access
under the acquisition contract, but does not replace the bootstrap heap or add
browser low-VA mappings, device/IOMMU ownership, or SMP allocation.

The new boundary's exact unsafe-keyword ceiling is **4**: the acquisition function
and three blocks for zeroing/shared-slice/mutable-slice construction. The new host
test file has ceiling **0**. Pure helper tests import production classification
and backing checks; the production ownership boundary is excluded under host
`cfg(test)`, with no fake Active or test-only physical authority. Both production
kernel targets must compile the real boundary. Guest smoke belongs to parent
integration and must establish zeroing, writes/readback, disjoint live allocations,
64 KiB alignment, drop/reuse, and coexistence with presentation. Host tests and
compile checks alone do not establish successful physical writes or complete the
browser heap/DMA goal.
