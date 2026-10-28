# Accepted allocator cost matrix

Investigation only: no accepted allocator header or browser code changed.

`matrix.cpp` was compiled and run only on Spark1, pinned to CPU 0, on
2026-10-27. Compiler: Ubuntu clang 19.1.1 at
`/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++`.
`LD_LIBRARY_PATH` was the sibling `host/usr/lib/aarch64-linux-gnu` directory.
Build: `clang++ -O3 -std=c++23 -pthread -Iinclude matrix.cpp -o matrix`.
Run: `timeout 30s taskset -c 0 ./matrix > samples.csv`; exit 0.
Host: aarch64 Linux 6.17.0-1032-nvidia, Ubuntu glibc 2.39-0ubuntu8.8.
One compiler job; no local builds/tests.

## Source provenance

The complete unchanged frg include tree is archived in evidence/accepted-frg-headers.tgz.
Source: Spark2
`/home/crab/Projects/AluminOS-closure15-normal01/work/native-source/mlibc/subprojects/frigg/include`.
The sharded_slab.hpp SHA256 is
`e4d972e7ba6bd8a2b2f64b63cb74299746a2c44a6f492c37ad47045032009e8f`.
It matches the accepted overlay header at
`/home/crab/Projects/AluminOS-closure15-normal01/work/accepted-allocator-overlay/include/frg/sharded_slab.hpp`.
Closest working example inspected: derivative13/tests/reactivation.cpp in
Spark2 `/home/crab/Projects/AluminOS-runs/run.7UruSpop/toolchains/cxx/arm-browser`.
It uses the same real mmap with prefix/suffix trimming to provide exact-size
aligned backing. The benchmark retains that policy, rather than modelling frg.

## Method and results

All 13 requested sizes, live rings 1 (immediate churn), 64 and 1024;
200,000 free/allocate pairs per sample, five repetitions. Raw samples and
per-cell medians are retained. Setup, 20,000-pair warmup and correctness checks
are outside timing. Both allocators use volatile indirect allocation/free
function pointers with matching noinline wrappers. Timed loops include identical
ring/index overhead, and measure warm allocation/free only, without payload writes.

Correctness checks cover distinct simultaneously live allocations, full requested
content preservation, eight-byte alignment and freeing on another actual thread.
A first harness run incorrectly required sixteen-byte alignment even for
allocate(8); accepted frg uses eight-byte bucket alignment there, so the corrected
check matches its contract. This is not a claim of full malloc ABI validation.
Cross-thread verification starts a thread before timing either allocator, so
host glibc is measured after its single-thread shortcut has been disabled.

Across 8–1024 byte cells, accepted frg medians are 11.12–12.01 ns/pair,
host glibc 12.49–12.70 ns/pair. At 4096 bytes frg is 11.65/12.28/14.22 ns
for rings 1/64/1024 versus glibc 46.37/39.48/39.33 ns. Thus this matrix does
not justify replacing frg's warm slab algorithm with a new object cache.
Sequential backend order and five bounded samples are sufficient for direction,
not a robust claim of small percentage gains. No browser gain follows from this.

## Native costs and next design

Inspection of actual native mlibc shows malloc/free traverse getAllocator(),
getMemoryPool(), and globalConfig(). Each uses lazy_eternal::get() with an
acquire initialization load; the pool additionally uses TLS. globalConfig is
already initialized by its startup guard. The host shim intentionally excludes
these wrappers, native TLS/sysdep dispatch, retention logging, and native mapping
cost. std::mutex substitutes for FutexLock only in the overaligned domain;
normal small-object paths do not use this mutex. Mapping occurs outside the
warmed timed loops. Native wrapper overhead remains unmeasured here.

slab_allocate runs slab_chunk_update on every allocation, checks the head chunk,
pops owner_free and decrements owner_count. Owned deallocation finds the chunk,
compares ownership, pushes owner_free, increments owner_count, then checks its
reactivation threshold (including a relaxed state load when reached). Retired
chunks use pending/active lists; fully freed chunks remain reusable backing,
not an mmap/munmap per free. This matrix covers reuse across exhausted small
chunks at larger rings, but not thread exit, randomized lifetimes or RSS bounds.

Concrete next experiment: measure the actual native malloc/free wrappers and
direct getMemoryPool allocation on the same guest workload before altering frg.
If the wrapper gap dominates, use an initialized TLS pool pointer fast path and
consolidated initialization in the OS libc, preserving the existing slow
lazy initialization for first use. Keep config debug semantics through a stable
initialized config reference. Preserve the existing domain and pool identity,
chunk owner pointer, remote-free atomics, inactive/pending transition protocol,
and native exact-size aligned lease unmap ownership. Do not move pooled objects
between independent caches or bypass remote deallocation. A candidate must pass
cross-thread frees, thread lifecycle, aligned/realloc semantics and backing
retention checks before guest browser measurement. No candidate is implemented.
