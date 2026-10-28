# ADR0106: ARM whole mappings follow retained table capacity

Status: implemented; native32MiB/128MiB allocation/exact release and64MiB
RW-to-RO-to-RW-to-unmap protection/retirement diagnostics pass.

A genuine allocator portability test exposed the inherited28MiB whole-mapping
limit. run.DsFLkYmm requested a committed32MiB mapping aligned to32MiB; allfour
attempts returned native EINVAL before any mapping was acquired. Effective
allocator options, heap/TLS initialization and primitive arguments were retained.
This was an OS admission limit, not a lack of RAM or an allocator timeout.

ARM map/protect/unmap already iterate bounded chunks of248pages. Each chunk uses
the existing256-entry publication journal, including ancestor headroom. The
whole owner holds one exact physical lease and virtual reservation, and no
whole-mapping-sized stack scratch is created. The fixed7168-page limit therefore
no longer describes the implementation's resource constraint.

ARM MAX_PAGES is now TABLE_PAGES*512, an upper bound on4KiB leaves addressable by
the retained table store. Ancestor tables, static mappings and other owners use
that same store; requests below the upper bound may still fail. This does not
promise that all capacity is available, grow the table store, reserve more RAM,
introduce overcommit, change page permissions, or grant numeric addresses authority.
The existing1TiB owned VA window exceeds this upper bound, including guard pages.

The libc VM personality now bounds representable foreign slice size (isize),
leaving actual resource admission to the native backend; exact retained owner
checks still govern protect/unmap. The duplicate28MiB personality gate was
exposed by the separate64MiB mmap diagnostic (run.ISNdM993,status31), retained
as a failed run before the correction.

The native backend now takes its per-mapping bound from the architecture for
anonymous, aligned, file-backed and diagnostic mappings. The pure file planner
receives the platform capacity explicitly. x86 keeps its existing7168-page bound.
Physical allocation, checked lengths, authentic owner consumption, root identity,
whole-reservation vacancy, per-chunk BBM/invalidation and actual entry verification
remain unchanged. Partial-publication failure still quarantines ownership; it
must never return partially published backing to the free frame pool.

Focused host tests pass15cases including a32MiB file plan accepted/rejected by
the supplied platform bound. Corrected source policy passes. run.wKbcG1ri uses
the identical osmidiag02 C++ artifacts as the failed run and passes real native
32MiB segments, a128MiB content check, cross-thread frees after creator teardown,
and five successful exact native releases. No engine source/archive changed.
Evidence: tests/runtime-performance/allocator/alternatives/native-{failed02,large03}.

This capability is general large-allocation support. It is not itself a measured
Speedometer improvement and does not accept a public malloc replacement.

run.KwnnMdyl with osmiviews03 passes the complete64MiB libc mapping test:
both ends of every one of16384pages preserve/check contents across RO then RW,
followed by successful exact unmap. It also passes the allocator lifecycle
checks. The preceding run.ISNdM993 failure remains distinct. Final host tests
pass15cases including32MiB C ABI mapping/protection/unmap and oversized-range
rejection with untouched output. Source policy passes on that final snapshot.
