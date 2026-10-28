# ADR0105: index the owned heap bitmap

Status: implemented; focused host checks and real ARM Google/Speedometer execution passed.

Actual native PC sampling identifies kernel heap reservation as a measurable
cost. Bitmap word scanning still grows with occupied prefixes across the
published 128MiB growth region. Preserve exact first-fit and absolute alignment,
while indexing free-run maximum/prefix/suffix lengths in a fixed-shape tree.

The bitmap remains authoritative. The index only proposes an offset; reservation
checks the requested bitmap span before marking it. Allocation and deallocation
refresh summaries under the existing allocator lock. Updates visit touched
parent ranges iteratively and stop when a layer is unchanged. Query failure
mutates neither bitmap nor summaries. Oversized regions unsupported by compact
u32 summaries retain the original bitmap path rather than gain a new limit.

Bootstrap summaries are statically initialized (98,292 bytes). Growth metadata
is prepared outside the lock and published with its bitmap. Authentic backing
ownership, retention, rejected publication, zeroed/realloc behavior and sole-CPU,
non-IRQ, non-reentrant allocation contracts are unchanged. This does not add SMP.
No new unsafe operation or allocation inside query/update is introduced.

The tradeoff is explicit: extra metadata and fixed update cost; empty heaps can
be slower, and awkward alignment can force extensive backtracking. The index
is not claimed universally faster or logarithmic for all aligned searches.
The 128MiB production growth tree uses about1.5MiB beyond its existing bitmap.

Differential tests cover210,000 mixed operations, exhaustive small maps and
fragmentation. All10 production heap API tests, platform tests and source policy
pass on Sparks. Bounded independent review found no blocker. Linked stack size,
real backing growth, guest rendering and application cost remain acceptance
requirements. See tests/heap/index/ and the integration review.

ARM run.V3BSgWtL passes rendered Google HTTPS/search/scroll. CPU5 run.C2h7TGVY
completes Speedometer2.0 at24.87, all480steps, unchanged30known Inferno exceptions.
This combined change does not establish a causal score improvement or Linux
parity. Linked heap search/refresh frames are128/80bytes; actual128MiB owned
heap growth passes. Evidence: tests/runtime-performance/heap-time/.
