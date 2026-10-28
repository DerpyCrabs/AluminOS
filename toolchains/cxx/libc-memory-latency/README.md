# Opt-in general memory-latency diagnostic

Entry: `extern "C" uint32_t aluminos_libc_memory_latency_probe()` in
native-latency.cpp. The exact same source body runs natively and on Linux;
only compilation flags, platform headers and the LibcLog adapter differ.
No allocator, engine, production builder or trusted interface is changed here.
Preparation read ROADMAP.md, HACKS.md, libc-clock-probe and libc-working-set.

The diagnostic maps real anonymous private RW memory using public mmap and
exactly munmaps it after each cell. It covers 4KiB, 64KiB, 1MiB, 16MiB and
256MiB with both 64-byte and 4096-byte strides (10 cells, 30 samples). The
4KiB/4096 cell has one node: an explicit same-address dependent-load control,
not a translation-working-set measurement. Nodes contain actual next pointers.
Sattolo's deterministic in-place shuffle creates one cycle visiting every node,
without a separate permutation/vector allocation. Its PRNG uses unsigned shifts
and XOR; modulo reduction has slight distribution bias, identically on both OSes.
The cycle order is deterministic for each node count, independent of addresses.

Every page is prefaulted before initialization. A complete cycle is validated
before timing: each pointer must be inside the mapping and on the node grid,
there must be no early return to the start, and the node-count-th successor must
return to the start. This proves all nodes are visited exactly once. A checksum
of the complete ordered index sequence is retained. Each repeat warms every
node before its envelope; after it, the cycle and its checksum are rechecked.

Each of three timed runs loads at least 1,048,576 dependent pointers, rounded
up to whole cycles (4,194,304 loads for the largest 64-byte cell). A noinline
chase function reads the pointer field through a volatile pointer lvalue; every
load depends on its predecessor. The timed loop has no allocator, checksum,
logger, clock, assertion or debug branch. Its returned pointer is checked and
published to a volatile sink. The measured envelope includes two public
CLOCK_MONOTONIC reads, call/return and loop control. No clock overhead is
subtracted. Timestamp conversion checks negative/range/overflow conditions;
start/end and cross-sample monotonicity are checked. Raw rows include bytes,
stride, nodes, virtual base, its actual power-of-two alignment, offset within
2MiB, repeat, steps, absolute timestamps, elapsed ns and ordered checksum.
PASS follows all 30 successful checks and exact unmaps. Failure codes within a
cell: 1 mmap, 2 page alignment, 3 initial cycle, 4 warm cycle, 5 start clock,
6 final clock, 7 timed return, 8 post-cycle/checksum, 10 munmap. Return status
is 100 + cell*16 + error; FAIL records the cell and error.

64-byte stride touches every assumed 64-byte cache line, including all page
offsets. 4096-byte stride touches only offset zero of each assumed 4KiB page;
it also stresses different cache-set conflicts. Thus the two strides do not
isolate TLB effects by subtraction. Physical cache indexing, actual cache-line
and page sizes, stage-1 page granularity, stage-2 host mappings/THP, translation
walk caches, physical placement, scheduling and VM CPU affinity can all differ.
The logged alignment is virtual and does not establish physical alignment or
block mappings. Warm traversal is not a claim that the largest set fits cache.
This diagnostic can establish a latency difference, not identify its cause or
predict allocator or application performance before measurements.

Run `./run-host-spark.sh` on Spark1. It verifies Clang19.1.1 SHA256
4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1,
compiles one job and retains full command, compiler, source and binary hashes.
It uses -O2 -std=c++23, host glibc headers/libraries and CPU5 affinity, with a
45-second external safety bound. The fixed work is intended for approximately
30 seconds or less, not an adaptive duration guarantee on arbitrary hardware.
No local compile/test is permitted. Native compile-only helper takes the closure
root and a fresh output directory, verifies that compiler hash and reuses actual
allocator.cpp compilation database flags, retaining command/build/object hashes.
Parent owns guest integration and matching Linux VM measurements; compare its
recorded native flags against host-provenance.txt before causal interpretation.

Spark1 host01 is warning-free and passes 10 cells/30 samples with aggregate
checksum 7854836153611897233. Raw logs and full provenance are retained in
evidence/host01/. Binary remains at
Spark1:/home/crab/Projects/libc-memory-latency01/host-memory-latency.
Source SHA256: e282247d17b0483334635a084e4b0a547605969ac27ddb89352c5c4b866f5d77.
This is host diagnostic acceptance only; no guest result or OS cause is claimed.
