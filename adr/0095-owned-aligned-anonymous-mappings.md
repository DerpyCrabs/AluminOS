# ADR0095 — Owned aligned anonymous mappings

Status: implemented; focused tests and actual aligned guest mapping verified.
Full browser benchmark remains in progress.

The genuine ARM browser's libc allocator uses frg sharded slabs. Without a
platform aligned-map overload, each backing allocation reserves up to256KiB
of extra physical memory solely to align an interior address. Speedometer2.0
run.H020fxw2 reaches122/480 before a692-page request fails:17560free pages,
largest488, after3489live mappings. This motivates exact aligned mappings
rather than a larger RAM profile or changes to benchmark/GC behavior.

The native service gains allocate_aligned_pages(count, alignment_pages). The
default supports ordinary page alignment and rejects larger requests. ARM's
browser backend consumes exactly count physical pages and publishes an aligned
virtual view using the same affine owner, zeroing, stack admission, root checks,
publication protocol and actual-table readback as ordinary mappings. Alignment
is a numeric placement property, not ownership authority. No physical alignment
is required and no backing slice survives publication.

The private VA arena preserves prefix/suffix alignment gaps as reusable numeric
holes. Arithmetic and power-of-two checks precede mutation. A split needing
extra metadata is skipped when full; an unrepresentable tail gap fails without
consuming the range. Unmap still requires the exact affine reservation and
completed invalidation/readback before either VA or physical backing is reused.

The libc boundary AnonAllocateAligned(size, alignment, out) retains the original
requested size in the existing allocation ledger. It validates exact rounded
lease size and pointer alignment. AnonFree still requires the exact pointer and
original size and rejects pinned/live references. Existing allocation delegates
to page alignment. The new C boundary has the same caller-owned output-memory
contract as AnonAllocate; no raw address creates a lease.

The genuine libc derivative must rebuild every allocator-header consumer against
one header overlay so template concept selection is consistent. Its policy
map(size,alignment) calls the new ABI, while unmap uses unchanged AnonFree.
Ladybird source, benchmark assets, clocks and benchmark callbacks are unchanged.

Focused numeric tests cover aligned split/reuse, gaps, full metadata and overflow.
Runtime tests cover exact owned leases, rejected malformed backends, pinning,
output preservation and exact free; both architecture ABI headers compile.
The integrated ARM smoke maps exactly12KiB at256KiB alignment, exercise
translated reads/writes, retire it and reuse its address before browser startup.
Evidence: tests/arm-owned-ranges/ALIGNED.md and
personality/libc/runtime/evidence/aligned-allocation.md.

Reviewed unsafe additions: boundary function+output write (2); export attribute,
function and forwarding block (3); one volatile-access block in the guest smoke.
The aligned numeric arena and backend integration introduce no unsafe blocks.
The synthetic runtime test file contains7 explicit test access/free blocks.
