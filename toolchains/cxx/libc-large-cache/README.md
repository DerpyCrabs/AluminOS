# Isolated libc backing-lease reuse candidate

Integrated in isolated osruntime03 candidate; native smoke and Google interaction
passed. Full application benchmark and default artifact acceptance remain pending. No frg
header, allocation algorithm, application munmap, runtime authority or browser
object changes. Scope is ShardedSlabBasePolicy map/unmap in allocator.cpp only.

`prepare.py ACCEPTED_ALLOCATOR_CPP NEW_OUTPUT_CPP` pins accepted source SHA256
49e9fafe787ac45fea47b3b5b5e4247a3c4ab82920c7d309ba30fb7e6c15deb1.
Compile the generated source with its original allocator.cpp flags and this
directory on the include path. allocator.patch is a reviewable resulting diff.
Parent can compose this replacement with the independently reviewed getter
transformation, taking care to preserve its global declarations. Do not blindly
run two pinned transformations on already changed input.

## Exact ownership contract

Accepted aligned-map policy returns the actual exact owned base and requested
page-rounded extent length. frg stores this pair in chunk_header for large
allocations, in overaligned_node for over-aligned allocations, and uses the same
pair on free/error cleanup. Slab chunk allocation uses the same policy; ordinary
frg slab chunks are retained by frg and are not currently unmapped. Policy unmap
is the sole transfer point from a dead frg backing lease into this private cache.
No application AnonFree/munmap interception occurs. The underlying runtime ledger
continues to own a real typed native page lease until exact raw AnonFree occurs.
The cache never fabricates mappings or treats integer addresses as authority.

Fixed metadata256slots,64MiB retained bytes, no allocations. Cache records exact
base/length and the actual base's power-of-two alignment (address lowbit). Lookup
requires equal length and adequate actual alignment. Incidental stronger address
alignment is safe for that still-live mapping. Content is retained, not zeroed;
malloc permits this and existing calloc must still zero requested payload.
No lease splitting, coalescing, resizing, independent cache domains or TLS cache.

A global existing FutexLock serializes metadata only. Its this_tid path reads
current TCB or existing FutexTid before TCB availability; no new futex behavior.
Raw mapping/freeing, logging and allocator calls remain outside the cache lock.
Slot pressure evicts a round-robin exact lease if incoming bytes also fit the
budget; otherwise incoming is returned directly to raw AnonFree. Byte-pressure
similarly bypasses retention. Detached eviction/reclaim bytes remain charged
until raw unmap completes, so the64MiB budget includes pending disposal. Counters
are synchronized; no manual_box/storage casts are involved.

Raw allocation miss follows existing native allocation. On error it performs one
bounded reclaim sweep then retries once; final failure retains the original
__ensure behavior. A reclaim sweep visits each slot once. Under concurrency new
leases may arrive after a slot is visited; full emptiness requires quiescence.
Double free is unsupported, matching the existing malloc ownership contract.

Diagnostic C exports:

    void aluminos_libc_large_cache_reclaim();
    size_t aluminos_libc_large_cache_retained();

They introduce no automatic startup/fini callbacks. At a quiescent acceptance
boundary call reclaim then require retained()==0. Existing frg retention logging
counts lease transfers at the allocator boundary, not physical raw mappings once
this cache is enabled; use the new retained-byte count to interpret raw retention.
Runtime mapping-ledger entries remain occupied for cached leases and released on
eviction/reclaim. Native capacity and retention must be checked in guest.

## Image/context lifetime

Inspected personality/libc/runtime/src/activation.rs: Activation::install publishes
once, refuses replacement, has no reset/unload; Runtime is immortal. RUNTIME-ABI.md
states one fused static component image with shared libc globals, not independent
per-component libc state. memory.rs keeps typed outstanding page leases and frees
only an exact matching base/requested size. Cache lifetime is therefore the same
image/domain as the existing frg pools and native runtime owner, not a new global
service spanning components or generations.

Each map/unmap/cache diagnostic first invokes existing native GetPid solely for
its Activation::get/Runtime::get_pid current-context and busy validation. This
preserves owner-context rejection even on a cache hit, which would otherwise
skip raw allocation's validation. No new imported authority or context assertion
is invented. Host tests stub this gate; parent must verify real native behavior.

Before explicit whole-image shutdown/revocation, stop producers/workers, finish
allocator use and fini callbacks that can allocate, reclaim on the still-valid
owner, require retained zero, then revoke/unload. Cache bytes must never survive
revocation for reuse by a new owner/generation. This candidate does not implement
reset/reinstallation or revoke-race support; existing runtime cannot reset, and
no arbitrary component-recovery claim is made. Do not reuse the same static
image/cache with a replaced runtime. Quiescent reclaim does not release live frg
objects or its retained small chunks; their original lifetime protocol remains.

## Focused host evidence

`make-test.py ACCEPTED_ALLOCATOR_CPP TEST.cpp` generates actual transformed policy
functions with Linux real mmap/munmap substitutes for native raw sysdeps, plus
actual unchanged accepted frg headers. A fixed ledger checks every raw unmap's
exact base/length and final maps==unmaps. Host std::mutex substitutes for native
FutexLock; no native synchronization behavior is claimed by this test.

Spark1 pinned Clang19.1.1, sibling host library path, one compile job:
`clang++ -O2 -std=c++23 -pthread -Iinclude -I. host-test.cpp -o host-test`.
`timeout 30s taskset -c 5 ./host-test` passed:
958rawmaps/958rawunmaps, actual content-preserving reuse, compatible alignment,
stronger requested alignment, injected failure/reclaim/retry, slot eviction,
64MiB capacity with2MiB leases, explicit empty reclaim, mixed actual-frg sizes
8..131072,16/524288alignment and cross-thread deallocation across six rounds.
Final test teardown releases frg-owned small chunks only after all allocator use;
production cache reclaim intentionally cannot release them. Generated test source
and exact result are retained. No local build or guest run, and no performance
or browser-gain claim follows from this correctness result.

## Expanded deterministic focused checks

Latest test result supersedes the958map count above:1219maps/1219exactunmaps.
Production implementation was not changed. Raw host unmap can be paused on one
specified lease before taking the host ledger mutex. Eviction and reclaim are
paused in separate checks while another thread performs cache take and release.
Assertions require detached bytes remain charged, block a64MiB incoming lease
from retention, then disappear only after disposal completes. Eviction's newly
inserted lease can be taken concurrently without making the detached victim
reusable. Quiescent final reclaim must be empty.

The incompatible alignment case reserves a larger actual Linux mmap, trims exact
prefix/suffix mappings and chooses a base exactly4096past a2MiB boundary. Its
retained4KiB lease therefore deterministically cannot satisfy2MiB alignment;
the actual aligned policy must obtain a different mapping. The fixed exact-range
ledger validates trimming output ownership and eventual raw release.

Both ordinary and aligned allocation entry points inject a first raw error,
assert exactly two attempts and successful reclaim/retry. For two consecutive
errors, a forked host child observes the actual transformed final __ensure abort;
its SIGABRT handler exits with a distinguished status only if exactly two raw
attempts occurred. Production failure handling is not changed to throw/catch.
These are focused host synchronization/ownership assertions; real native context,
FutexLock and typed ledger execution remain parent guest responsibilities.

Actual unchanged frg include path used on Spark1:
`/tmp/aluminos-allocator-matrix/include`. It was extracted from
`tests/runtime-performance/allocator/evidence/accepted-frg-headers.tgz` in this
repository, not an expected-but-missing toolchains-local frg path. Archive SHA256:
d4821c482a288d4cfde5b8cef013d44d84b52ffd57379e936fd9bd66259a94c7.
Original source is Spark2 closure15-normal01/work/native-source/mlibc/subprojects/
frigg/include. Used sharded_slab.hpp SHA256:
e4d972e7ba6bd8a2b2f64b63cb74299746a2c44a6f492c37ad47045032009e8f;
slab.hpp ac5104802d10e3a3673d7961ab5c6f48be986a62c6c0910d147dfad4d342b80d;
manual_box.hpp f940dc7debebdf336d1fdb3fb6c4cc47f5e852ce6442cb9c20b86bacce387f41.

## Native baseline/candidate acceptance and timing entry

Compile native-smoke.cpp with actual allocator.cpp flags, actual internal headers,
accepted retention-log.h, and ALUMINOS_CACHE_EXPECT_REUSE=0 for baseline or1 for
candidate. Parent entry invokes the unchanged exported signature:

    extern "C" uint32_t aluminos_libc_large_cache_smoke();

Baseline defines private translation-unit stub retained/reclaim functions; it
introduces no conflicting exports. Candidate references real cache exports.
Require BEGIN(expect-reuse),18SAMPLEs and PASS with return0. Run once before
browser work, then stop diagnostic image. Scoring bundles omit this smoke.
Status1=clock,2=policy contract,3=API/handoff,4..6=setup/warmup,7..8=clock,
9..11=allocation/content/uniqueness,12=budget,13..14=reclaim-not-empty.

Direct actual ShardedSlabBasePolicy ordinary/aligned methods test exact reusable
base/content on candidate, alignment on both builds,64MiB saturation with40live
2MiB leases, bounded retained bytes and fully empty quiescent reclaim. Actual
calloc/realloc grow/shrink and posix_memalign test payload/alignment; one worker
validates and frees a65,536byte actual malloc object. No more than one thread is
created. Current-context negative fault injection is deliberately absent; actual
GetPid context checking and native FutexLock/runtime-ledger behavior remain
native integration acceptance requirements.

Large timing matrix uses actual exported malloc/free through volatile indirect
pointers, sizes65536/262144/1048576, rings1/16, three repetitions256pairs each.
Setup,64pair warmup, full payload/unique-live checks and sample logging are outside
timing. Total30s budget is checked between samples; use an external guest timeout
for blocking calls. Policy contract allocates80MiB live at its bounded peak,
then releases/reclaims before matrix. No benchmark-only allocation policy or
size-specific optimization is added.

Parent inspected accepted frg chunk_header/free_object placement construction:
required allocator metadata is initialized on reuse. Therefore dirty retained
backing is valid for these policy callers; no implicit anonymous-zero assumption
is made. calloc still explicitly zeros its requested object. No application
AnonAllocate contract is changed: raw allocation still returns fresh zeroed
pages, while this private policy can satisfy a lease from already owned backing.

Both macro variants passed host syntax compilation on Spark1 pinnedClang19 -O2,
using the exact accepted ShardedSlabBasePolicy declaration extracted into a header
shim and actual retention-log/runtime-v1 headers. This validates the smoke source
syntax only; it does not replace parent compilation against full real mlibc
headers or native execution. No guest run or timing result is claimed here.
