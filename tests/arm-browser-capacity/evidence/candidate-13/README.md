# Candidate13: separate public Google8192 capacity profile

Real Google run.UJ6cBs9u rendered image/text results after form search, then hit
Manifest(Capacity), requesting64 pages at3856 live mappings/229132 pages/8260
maps/624 tables. Exact failure hash/tail is retained separately. This workload
is distinct from the completed Speedometer profile; no Speedometer rerun or
GC/slab-cache policy change was made here.

Only four production files changed: boot_memory.rs MAP_CAPACITY; browser_guest.rs
anonymous constant/owner stack pages; main.rs bootstrap stack request; and
personality_threads.rs central stack constants/admission. Public Google means
`test-browser-google && !test-browser-speedometer`. Arena and EXTENT already
derive MAP_CAPACITY, so no architecture/backend/allocator edit was needed.

| Capacity | Public Google | Speedometer unchanged | Ordinary unchanged |
|---|---:|---:|---:|
| MAP |8192|4096|512|
| libc anonymous slots |8192|4096|1024 browser|
| ARM owned-VA holes |8192|4096|128|
| physical partition extents |16896|8704|512|
| bootstrap stack |8MiB|4MiB|1MiB|
| worker usable floor |8MiB|4MiB|prior request policy|
| initial browser owner |16MiB|8MiB|4MiB|
| remaining mapping guard |4MiB|2MiB|prior native policy|

Google/Speedometer RAM2GiB, TABLE_PAGES2048 and child lifetime record256 remain.
Other/default/x86 launch behavior is unchanged. Derived physical partition
capacity remains2*MAP+512, a finite diagnostic allowance rather than arbitrary
fragmentation guarantee. No ownership, alias, stale-handle or retirement check
was relaxed; central admission is shared by browser/backend/thread consumers.

## One publicGoogle build and actual stack ancestry

Single Spark3 browser-google build-only `run.QAuZ6LC6`, invocation
`run-1793108000701805279-1673896`, passes max8 jobs. Same frozen arch-check passes
once. Exact ELF/source, complete build, analyzer and actual prologs/calls are
retained. No guest or additional image build/test by this task.

| Actual function | Frame bytes |
|---|---:|
| kernel_main |3330224|
| FrameOwner::acquire |405696|
| takeover_inner |2000128|
| prepare_with_shared_firmware |661744|
| boot_manifest8192 |655520|
| browser_guest::setup / enter |6999136 /7328|
| extend_mapping_inner256 |1026528|
| preflight_extension256 |770544|
| publish_extension256 |1356464|
| change_owned |2475312|
| inspect_tree |166144|
| ManifestLookup8192::new |65600|

Manifest sort retains384-byte quicksort frames, limit2*floor(log2(8192))=26.
Conservatively27*384+4*64+144+32=10800, rounded up to12288 (12KiB). Pinned Rust
source hashes/depth basis are retained; IdentityIndex2048 constructor/sort is a
smaller sequential branch. Inspection bound166144+65600+12288=244032. Walker
branch with4*368+80 is smaller; constructors/walker are not nested together.

Bootstrap = main3330224 + smoke704 + runtime176 + change2475312 + inspection244032
=6050448 bytes (~5.77MiB), leaving2338160 under8MiB. Main+takeover+inspection
=5574384 and main+pool acquisition3735920 are smaller. Boot preparation plus
manifest generation under main4647488 is also smaller. Actual compiled frames
include large constructor/copy storage, not only final array sizes.

Conservative browser allocation/protection chain = export96 + ledger752 +
ordinary map_zeroed272 + publish224 + host128 + runtime176 + change2475312 +
inspection244032 =2720992, leaving1473312 under4MiB remaining guard. The explicit
aligned path skips map_zeroed. Aligned map/publication2628848 is smaller;
preflight/publication are sequential siblings. Thread replacement/drop2720832
and PrepareStack+stack+map/publication2630112 are smaller too.

Startup = scheduler80 + Foreign16 + enter7328 + setup6999136 =7006560. Adding
metadata conservatively totals9727552 (~9.28MiB), leaving7049664 under16MiB owner.
Setup returns before foreign entry; dispatcher/main frames do not remain on its
actual switched stack. Worker8MiB floor/4MiB remaining admission remain strict.

These are finite changed-path bounds, not universal C++ recursion/panic-path
guarantees. Parent owns actual Google verification. The completed Speedometer
profile's listed capacity values are retained explicitly, with no rerun here.
