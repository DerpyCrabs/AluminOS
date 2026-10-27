# Heap scan correction review — 2026-10-26

Scoped source approval by the parent, which did not author this correction.
No new tests/builds were run for this review. Guest acceptance remains pending.

Inspected `kernel/src/heap.rs:239`–`297` and the retained original-to-changed
patch. `next_bit` masks the first partial word, chooses the lowest matching bit,
and excludes results beyond the supplied end. Advancing a bitmap word never
skips a qualifying bit. `reserve` only skips occupied starting units before the
original absolute-address alignment; its occupied-bit search returns the same
first conflict as the original scalar loop. All arithmetic remains bounded by
the published region capacity and checked layout/address calculations.

`mark` intersects each word with the requested range. `take` is always 1..=WORD_BITS,
so neither shift equals the word width; adjacent allocations are preserved on
both set and clear. No ownership, locking, allocation, deallocation, backing
lifetime or public API contract changed. Production unsafe count remains **7**.

Saved evidence in tests/heap/evidence/scan records both failing work bounds,
120,000 deterministic first-fit comparisons, ten existing heap tests and the
actual fontdue workload. Uninstrumented host parsing fell from 97,295 to 696 ms
with the same 175,174 allocations, 6,253 glyphs and zero live bytes after drop.
That establishes the bottleneck and host correction, not a guest speed claim or
comparison against a Linux guest. The original timed-out text guest is retained.

Also inspected the host benchmark router: its startup System allocation remains
permanently retained, static arena and dynamic region are disjoint, routing on
free uses the originating address range rather than current ACTIVE, and no
logging occurs during allocator calls. This is a single-threaded host fixture,
not boot authority. Exact fixture ceilings: scan-benchmark.rs **8**,
scan-tests.rs **0**; ten prior API tests retain their approved budget.
