# Deterministic mixed-lifetime investigation

No algorithm changes. Both sources build only on Spark1 with pinned Clang19.1.1:
`clang++ -O3 -std=c++23 -pthread -Iinclude mixed.cpp -o mixed`.
Use the unchanged canonical frg header tree archived beside the earlier matrix;
sharded_slab.hpp SHA256 remains e4d972e7ba6bd8a2b2f64b63cb74299746a2c44a6f492c37ad47045032009e8f.
Compiler and LD_LIBRARY_PATH match the first matrix. Single compilation job.

Each invocation: `taskset -c 5 ./mixed BACKEND GEOMETRIC BURST LIVE TOUCH [CLASSES]`.
BACKEND0=glibc,1=accepted frg. Fixed seed, precomputed traces; no random generator
in timing. CPU5 affinity is fixed; sysfs reports core5, sole thread sibling5,
capacity997. lscpu reports a different core grouping; raw topology is retained
rather than assuming its display describes physical sharing correctly.

Sizes8,16,24,32,48,64,96,128,192,256,512,1024,2048,4096,8192,16384,32768,65536.
Uniform means equal probability of these size classes. Geometric assigns75% to
class0, then75% of remaining mass to each next class (last receives tail).
Random replacement selects a live slot uniformly; burst64 frees64 distinct
consecutive slots before refilling. Rings512/4096 retain objects across varying
lifetimes. TOUCH1 writes up to64payload bytes per allocation; TOUCH0 writes none.
Setup, full content/unique ownership correctness replay, a real cross-thread
handoff and warmup are outside timing. Post-run live-set ownership/content checks
are also outside timing. Cross-thread receiver uses its own frg pool.

Each process performs131072pairs/sample,5samples after one full trace warmup.
Matching volatile indirect calls and noinline adapters are used for both backends.
The exact replay repeats across samples; this is a bounded steady-state synthetic
workload. Large allocations can map/unmap during timing. No native TLS wrapper
is simulated: actual native boundary costs were measured separately in native01.

Process virtual address space is capped128MiB; frg backing also capped96MiB,
including transient aligned-map space. Actual recorded RSS across mixed01 is
at most37648KiB; controls stay below this. No system tuning. Each entire batch
was wrapped by `timeout 30s`; both exit0 with32successful process checks and
160raw samples. Backend order is sequential and may bias small differences.

mixed01 batch loops BACKEND0/1, GEOMETRIC0/1, BURST0/1, LIVE512/4096, TOUCH0/1.
controls batch loops CLASSES14/17 (ceilings4096/32768), BACKEND0/1,
GEOMETRIC0, BURST0/1,LIVE512/4096,TOUCH0/1. Separate process per cell avoids
cross-scenario retained backing. Repeated CSV headers delineate processes;
control rows1–16 have4096ceiling and17–32 have32768ceiling. Archived source
snapshots match each run; the current source accepts the optional class ceiling.

| Uniform size ceiling | glibc median ns/pair range | frg range |
|---|---:|---:|
|4096|20.75–26.52|9.78–11.41|
|32768|30.88–35.09|11.20–14.61|
|65536|33.23–42.84|308.96–430.46|

Geometric-small cells have frg7.82–8.59ns/pair: random replacement is roughly
comparable to glibc7.33–8.75; burst64 frg8.27–8.43 versus glibc19.34–20.92.
The decisive boundary is32768: accepted policy's13buckets end at32768;
65536uses large_allocate/deallocate and real mmap/munmap. Removing that class
reverses the large slowdown. Thus these measurements suggest investigating
large-object native mapping/reuse paths separately; they do not establish that
slab metadata/cache misses are worse than glibc under mixed churn. Slab-only
uniform controls remain faster even at4096live entries and payload touches.
This is not evidence for caching native large objects without an ownership/RSS
budget, and no allocation optimization has been implemented.

Host perf cycles/instructions/cache-misses/branch-misses were attempted and denied
at perf_event_paranoid4. The denial is retained; no permissions/config changed.
Cache-miss attribution is therefore unproven. No browser CPU improvement or browser
allocation-size distribution follows from this matrix or its synthetic mixes.
