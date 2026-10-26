# Heap and RAM filesystem integration review

Parent review of separately implemented source, 2026-10-26. Conditional readiness
for first guest smoke; no component-runtime, performance or final-goal acceptance.

`kernel/src/heap.rs`: the arena is a private aligned UnsafeCell, permanently held
by the static allocator. Its unsafe init checks the complete object (including
bitmap/lock) against authentic retained image bounds and consumes failed attempts.
The caller must retain Active and the whole image's RW/NX data mapping. Metadata
access at with_state is serialized by Acquire/Release; no allocation/formatting
occurs while locked. reserve checks size/alignment/address arithmetic and finds
unoccupied 16-byte runs; marking never reaches outside the fixed bitmap. Returned
pointers derive from the arena pointer, not reconstructed integer provenance.
Matching GlobalAlloc dealloc clears the original rounded run; default realloc
and zeroed allocation can use the same contract. Exact unsafe ceiling6 approved;
standalone host test7 and freestanding wrapper0. Interrupt/reentrant/SMP allocation
and per-component reclamation remain unsupported, as explicitly documented.

`services/filesystem/src/lib.rs`: reviewed canonical absolute UTF-8 path handling,
parent-directory resolution, typed errors, offset/length checks, zero-filled
extensions, nonrecursive removal and owned listing snapshots. The backend-neutral
trait exposes direct Rust calls and contains no descriptor table, errno or
architecture code. RAM storage owns its map/data. Future ext4 can implement the
same interface; durability, arbitrary Unix byte names, handles, mount policy and
persistent storage are not implemented or claimed. Exact unsafe ceiling0.

Focused worker evidence: heap6 tests and both freestanding builds in
spark-2:/tmp/aluminos-heap-MArFkP; filesystem4 behavior tests and both target builds
in spark-2:/home/crab/Projects/AluminOS-runs/filesystem.VWMKDMY0. Parent read source
and these recorded contracts; no passing tests were repeated for this review.
First guest integration must validate real allocator use and filesystem CRUD on
both architectures. OOM still follows the open bootstrap-abort policy.
