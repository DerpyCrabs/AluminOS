# Allocation retention: read-only findings

Run `run.ypGlVXYJ` reached 143/480 before physical allocator partition metadata
capacity failed: last aggregate 3744 live anonymous mappings / 214855 pages /
27968 lifetime maps; failed aligned allocation19pages reported
`availability=(4096, 224153, 206151)`. Thus physical free space remained; this
failure alone does not establish a leak or missing GC hook. Parent owns extent
capacity8704 and integrated stack verification. Subsequent run10 was still live
at67/480 with2402live /145673pages when this note was requested.

## Inspected genuine source and provenance

Ladybird/mlibc/frg paths below are relative to Spark1
`/home/crab/Projects/AluminOS-cxx-arm/browser-base/native-source/`.
The existing pinned archive/source identity is recorded in
`toolchains/cxx/arm-browser/base-archives.json`, `recipe.lock.json` and the
active derivative manifests. The inspected allocator derivative source was
`/home/crab/Projects/AluminOS-cxx-arm/refresh-11/source/allocator.cpp`.
No new source hashes or builds were generated for this investigation.

* `ladybird/Libraries/LibGC/Heap.cpp:60–69`: allocation synchronously invokes GC
  after its threshold, initially4MiB (`Heap.h:154`), then based on live cell
  bytes. Collection does not require a platform event-loop GC pump.
  `Heap.cpp:265–288` respects explicit GC deferrals; `671–679` performs pending
  collection when deferral ends. This proves an automatic collection path
  exists, not that collections were observed in this guest.
* `Heap.cpp:591–645` sweeps unreachable cells, tracks live/collected bytes and
  empty blocks. `HeapBlock.cpp:40` calls the actual cell destructor.
  `CellAllocator.cpp:51–58` destroys an empty HeapBlock and returns backing to
  its BlockAllocator. `BlockAllocator.cpp:46–70,100–129` caches and reuses these
  blocks; cached blocks are not live JS objects. Read-only llvm-nm of pinned
  `browser-base/build/aarch64-browser/lib/liblagom-gc.a`, member
  `BlockAllocator.cpp.o`, showed no undefined `madvise` reference. Thus this
  compiled target does not discard physical backing on cache insertion.
* `mlibc/subprojects/frigg/include/frg/sharded_slab.hpp:139`: slab chunks are
  256KiB. Owner/threaded frees (`630–708`) return objects to chunk freelists;
  update/refresh (`500–564`) make reusable chunks available on later allocation.
  There is no slab-chunk unmap path in this pinned implementation.
  `large_free:732–741` and `overaligned_free:795–812` do call policy.unmap.
  Freed small-object capacity can therefore remain in anonymous backing.
* `ladybird/Libraries/LibWeb/Bindings/MainThreadVM.cpp:96` is the genuine VM
  initialization used by `personality/libc/browser/Engine.cpp`. The intentional
  process-lifetime VM reference there does not disable ordinary collections.

Official Speedometer2.0 source is pinned WebKit revision
`67c14ad5dc159daa71b48d3a5a6d354edd87d7b2`, tree
`130bc122746cfd3e79aa4485fd02091ce281c4a6`, file manifest
`72aaeb45e871aacc65a3cc062254be8f6c23a4cb5f8e201f86292d18b8415c2f`
(`toolchains/speedometer-2.0/evidence/prepared.json`). Inspected Spark3 root:
`/home/crab/Projects/AluminOS-runs/speedometer-2.0-67c14ad5/Speedometer2.0`.
`resources/benchmark-runner.js:60–65` removes the prior iframe and nulls its
reference. No missing runner iframe teardown was demonstrated.

## Actual serial and uncertainty

Retained serial:
`target/remote-evidence/spark-3/run.ypGlVXYJ/logs/run-1793103262585985255-800908/aarch64-browser-speedometer-1793103289278195615-800908/serial.log`.
At lifetime map27520 it reports live3582/pages209441, then at27584
live3509/pages207877. Reclamation therefore occurs; the mapping count is not a
simple lifetime allocation counter. Final sample27968 reports3744/214855.

Current logs cannot distinguish growing reachable JS/DOM objects from GC block
cache retention, libc slab retention, other native allocations or a genuine
lifetime defect. GC reports default to false. No source evidence justifies
claiming that every remaining mapping is legitimate live benchmark state,
that collection is absent, or that a specific root causes retention.

## Minimal discriminating counters, if authorized

Add aggregate completed/deferred GC counts, collected/live cell bytes and
empty/cached block counts; the existing sweep already computes most values.
Separately classify frg backing create/free totals and current bytes as slab,
large and overaligned, reporting at bounded cadence alongside suite progress.
If live GC bytes plateau while cached/backing bytes grow, allocator retention
is implicated. If collections never complete, examine deferrals. If live bytes
rise across iframe removal despite collections, inspect root origins and
retained documents next. Avoid per-allocation logging, forced GC, threshold
changes, cache-policy changes or benchmark modifications before that evidence.

Investigation was read-only: no implementation, compilation, tests or guest
changes; this note only persists the already reported findings.
