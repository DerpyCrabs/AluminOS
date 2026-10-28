# ADR0112: pooled owned backing for native allocator extents

Status: native pooling/API/lifecycle and browser interaction pass; performance
trial regresses. Subsequent descriptor indexing passes focused host checks and
native compilation; guest validation of that change remains pending.

The first public jemalloc guest passed API and lifecycle probes but failed while
loading Google: ARM incremental preflight reported Manifest(Capacity), with7977
live views and only41424 mapped pages. This is mapping metadata pressure, not
physical RAM exhaustion. One owned mapping per small allocator extent is an
inefficient integration with the whole-owner platform contract.

The native page adapter now packs extents smaller than2MiB into2MiB aligned
AnonAllocateAligned leases. Large extents and alignments above2MiB retain exact
owned allocations. A fixed, allocation-free descriptor table accommodates4096
backing pools (8GiB of backing); a failed pool admission can fall back to the
exact path. This is separate from the upstream allocator's object bins/tcaches.
No Ladybird, benchmark, native mapping permissions or retirement rules change.

Each pool records occupied base pages, dirty pages and exact extent lengths.
A bootstrap-safe mlibc mutex serializes descriptor access. Aligned first-fit
reservation never overlaps a live extent. Newly acquired backing is zero by the
native contract; reused dirty ranges are zeroed before publication. The upstream
adapter may therefore continue reporting committed, zeroed extents honestly.
A pooled release requires a matching active extent start and exact length
before mutation; callers retain the usual live-pointer/quiescence obligation. The
last released extent returns the entire exact lease through AnonFree; earlier
releases only update private suballocation metadata. No partial native unmap,
reserve/decommit or purge support is fabricated. Upstream split/merge remain
disabled. Mapping failure/quiescence obligations remain with the existing native
owner API. Kernel allocations do not enter this C allocator, so acquiring or
retiring backing while holding the pool lock cannot recursively acquire it.

Diagnostic builds count actual backing maps/unmaps/live bytes. Production builds
omit these counters. The guest probe exercises9000 simultaneous4KiB extents,
checks every byte, frees/reuses alternating extents with zero validation, verifies
the remaining live data and requires exact return to the preceding backing byte
count. This exceeds the failed manifest's mapping count without enlarging its
capacity. It also checks public allocation/error/alignment APIs, thread exit and
late frees, and release of a large direct mapping. These are required actual
native results, not claims inferred from source or compilation.

Performance acceptance remains genuine Google interaction followed by the
unchanged official Speedometer2.0 workload. The pool is an OS/interface feature;
no benchmark score is implied by reducing mapping pressure.

run.JWlSoYpX/osjepublic05 passes all probes:9000 extents use17 backing maps,
then return to the exact starting backing byte count. Real Google consent renders.
The diagnostic reaches its120-second deadline before interaction; this is not
whole-run/browser acceptance. Production verification remains separate.

The first production pooled candidate completes Speedometer at28.78, below the
retained baseline; pooling solves mapping capacity but is not an accepted speed
improvement. A subsequent implementation removes descriptor-capacity scans:
live leases are indexed by their2MiB address in4096 hash buckets, while a doubly
linked list contains only non-full pools. Zero encodes a null link, avoiding
bootstrap constructors. Retired descriptors are recycled through a free list;
unused descriptors are admitted monotonically. Hash collisions use live chains
and exact address-range checks, never treat an index match as ownership proof.
Last-free retirement removes both indexes before descriptor reuse, under the
existing lock. Direct allocations retain exact native release. Allocation may
still search fragmented non-full pools; no constant-time worst-case claim.

The focused host model compiles the actual adapter with an exact-lease service
model and checks capacity overflow/fallback, complete descriptor recycling,
full/non-full transitions, dirty reuse, mixed alignments and exact recovery.
It is deliberately distinct from real native mapping acceptance. Full logs and
objects remain remote; allocator/backing-pool/result.json is the compact result.
