# Private SIMD copy host comparison

One native Spark1 run, CPU5, one build process and one benchmark process. No
local compilation or execution. matrix.c adapts the closest existing
mapping-performance/memory-primitives/linux/copy.c harness. All scalar/SIMD/glibc
correctness checks passed. Production integration and guest acceptance are
separate work; this evidence does not claim an application speedup.

The pinned accepted Clang19 binary compiled with -O3 -fno-builtin and warnings as
errors. run.py records reproducible commands; command.json records this run.
The initial build rejected misleading indentation; the corrected source built
and ran successfully. environment-during.txt was captured during this run;
there is no fabricated before-run snapshot. It records CPU5 affinity, topology,
compiler/libc/source/binary hashes and concurrent processes. environment-after.txt
retains libc build identity and final hashes. disassembly.txt retains the actual
indirect call and all three linked entry bodies; glibc IFUNC addresses and library
are in check.txt. This is native Linux on Spark1, not the Linux comparison VM.

Correctness checks every size0..256, every16x16 source/destination alignment pair
for memcpy, and every overlapping displacement from -n through +n at every
source residue0..15 for memmove. A separate byte-loop snapshot oracle checks the
whole1024-byte test arena, untouched canaries, unchanged source and return value.
Exact start/end guard pages are independently selected for source and destination
for both APIs, covering0..256 and257,511..513,1023..1025,4095..4097,16KiB,64KiB,
1MiB,16MiB. Patterned overlapping guards cover both directions at displacement1.
Guard tests check boundary canaries and copied bytes; broad measured cells check
the full n+8KiB arena including source and untouched destination contents.
Large-size alignment/residue coverage is representative, not exhaustive.

Timings cover34 sizes0..16MiB, five source/destination offset pairs
(0,0),(1,0),(1,3),(15,1),(63,31), both APIs and two overlapping memmove directions
with displacement17. Three warmup and21 retained samples per cell are recorded.
Implementation order rotates each trial. All three use the same noinline wrapper
with volatile function-pointer calls, loop, buffers and timer envelope. Byte
initialization, oracle, output, content checks and return checks are outside the
timer pair. Calls repeat the same buffers, so these are warm repeated-buffer
measurements, not cold streaming bandwidth. Overlap timing uses uniform bytes to
avoid evolving expected contents; independent correctness uses patterned bytes.
For sizes<=17 the nominal overlap scenarios are disjoint or empty.

Representative scalar-time / SIMD-time ratios (above1 means SIMD is faster):

| Size | aligned memcpy | offsets(1,3) memcpy | backward-overlap memmove |
| --- | ---: | ---: | ---: |
| 128 | 1.021 | 0.949 | 0.993 |
| 256 | 1.102 | 1.052 | 0.993 |
| 512 |  |  | 0.750 |
| 1024 |  |  | 0.650 |
| 4KiB | 1.097 | 1.101 | 1.017 |
| 64KiB | 1.074 | 1.072 | 1.115 |
| 1MiB | 1.051 | 1.177 | 1.095 |
| 16MiB | 1.004 | 0.971 | 1.010 |

Small0..32 byte copies are largely equal at this measurement resolution. Other
small unaligned cases regress about5..7%; overlapping33-byte moves regress about
8%. Backward-overlap511..513B regresses about33%, and1024B about54%. The evidence
supports neither an unconditional host win nor replacing production solely on
these results. For aligned64B through16MiB, glibc/SIMD ratios are approximately0.99..1.004;
the candidate generally tracks the host glibc copy path. Resolved glibc code
is identified by library hash/IFUNC addresses, without assuming its algorithm.
Full per-cell medians and p95 are in summary.json, all raw samples
(including warmups) in raw.csv. Re-run with python3 run.py from this directory;
that intentionally starts a new remote build and matrix, overwriting evidence.
