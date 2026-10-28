# Bounded cold working-set probe

Investigation only; no production headers or browser files changed. Built/run
only on Spark1 CPU5, one compiler job. Compiler 19.1.1 and binary SHA are in
provenance.txt. Accepted header SHA e4d972e7ba6bd8a2b2f64b63cb74299746a2c44a6f492c37ad47045032009e8f.

The existing mixed.cpp harness is the closest example. This derivative uses its
real frg mmap policy, indirect matching wrappers, actual cross-thread frees,
full content checks and unique live ownership checks. Uniform 64..32768 powers
of two keep every object slab-backed. Objects retain their precomputed size
through churn; random replacement samples live slots, burst64 uses a shuffled
permutation with 64 distinct slots per batch. Both backends replay identical
traces. No random generation occurs in timing. Three samples after warmup;
65536 operations minimum, or enough to cover the live set, rounded to 64.

1/16/128/512MiB denotes requested live payload. All payload is physically
written, including a volatile write to every cache line before each sample.
CPU5 sysfs reports 8MiB last-level cache. Thus the large cases exercise genuinely
larger-than-cache resident data, without claiming every allocator access misses.
Inside timing additionally writes every cache line after each allocation;
outside timing performs allocator churn only. These measure distinct workloads.
Random replacement immediately reallocates a freed object's size, so its
free-list head can remain hot; burst64 provides multiple nodes per pop sequence.
This is a general working-set sensitivity test, not a browser allocation trace
or proof of the suspected dependent-load stall. Size/lifetime correlation,
allocator layout, memory traffic, and native wrappers differ from the browser.

All 32 original processes and 32 candidate comparison processes passed; reverse
order confirmation adds 18 passing processes. Address-space limit 2GiB, frg
backing cap 1.5GiB. Highest observed RSS is recorded in checks.txt (about704MiB
for frg's512MiB payload); no 8GiB sweep. Primary batches each had120s/70s limits,
confirmation30s. Actual all three batches completed well below these limits.
No hardware cache counters were collected. No local build/test was run.

Median ns/free+allocate pair, original baseline:

|MiB|random outside glibc/frg|burst outside glibc/frg|random inside glibc/frg|burst inside glibc/frg|
|--:|--:|--:|--:|--:|
|1|21.02/11.25|20.89/9.63|79.24/72.88|79.82/71.56|
|16|25.23/17.57|22.36/13.41|168.27/160.90|170.39/148.77|
|128|47.08/35.21|48.67/24.95|404.51/286.16|378.29/274.31|
|512|171.41/66.45|141.88/43.52|542.09/376.30|467.73/318.83|

## Isolated prefetch

prefetch.patch applies only to a private copy of accepted headers. Immediately
after owner_free pop/count decrement it prefetches nonzero new owner_free.
No ABI, layout, synchronization, ordering, ownership, or allocation algorithm
changes. Pointer proof: chunk_create constructs offsets from first_object_offset
through offset+object_size<=chunk_size; zero is the terminator. Owned frees push
objects from this same slab. Remote lists likewise contain objects in the same
chunk and are merged by the existing refresh operation. Consequently a nonzero
owner_free denotes a currently free object inside the still-owned mapped chunk.
Only the owner consumes this list; the prefetch neither reads another object's
next nor dereferences zero. The candidate makes no broader corrupted-metadata
safety claim. The exact private-header hash is in provenance.txt.

Candidate-first comparisons retain every sample/regression in candidate-samples.txt
and medians in candidate-medians.json. At512MiB random/outside: baseline68.32,
candidate60.26ns (-11.8%). Reverse order over three fresh processes each confirms
67.53 vs61.07ns (-9.6%). This is a potential lead, not an integration decision.
128MiB burst/outside initially improved8.4%, but reverse order gives25.497 vs
25.496ns: no repeatable benefit. At1MiB random/inside initial regression4.8%,
reverse confirmation71.15 vs71.91ns (+1.1%). Other rows include small regressions;
512MiB burst/outside regresses0.84%. Inside-touch512MiB effects are about0–2%.
Synthetic improvement does not establish browser gain or attribute its cause to
cache misses; retain baseline and measure native workload before integration.

## Reproduction on Spark1 (single job)

Unpack ../evidence/accepted-frg-headers.tgz into include/, verify accepted SHA,
then set LD_LIBRARY_PATH to
/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu.
Compile using /home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++
-O3 -std=c++23 -pthread -Iinclude working-set.cpp -o working-set.
Run taskset -c 5 ./working-set BACKEND MIB BURST INSIDE, where BACKEND0=glibc,
1=frg; MIB1/16/128/512; BURST0/1; INSIDE0/1. Original order loops MIB, BURST,
INSIDE, BACKEND in that sequence. For candidate copy include/ to candidate/;
apply patch with patch -d candidate -p1 < prefetch.patch, and compile the same
source/options with -Icandidate -o prefetch. Comparison loops MIB/BURST/INSIDE,
then prefetch/working-set. Reverse confirmation loops three rounds and cells
512/0/0,128/1/0,1/0/1, then working-set/prefetch.
