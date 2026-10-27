# ARM derivative13: capacity-aware frg chunk reactivation

The genuine pinned frg sharded allocator used a fixed reactivation threshold8.
Default13buckets include32768-byte objects. A256KiB chunk's first object begins
at32768 after aligning its header, so it holds only7objects. An exhausted chunk
therefore cannot reactivate even after every object is freed: neither owner nor
threaded count can reach8. This is an actual allocator reuse defect, distinct
from the intentional GC block cache observed by diagnostic12.

## Bounded fix

Only source/include/frg/sharded_slab.hpp differs from derivative12. A shared
first_object_offset helper retains the exact creation geometry. Threshold is
`min(8, (actual_capacity + 1) / 2)` for that bucket, using the same offset.
32768capacity7 gives4;16384capacity15 retains8; all smaller default buckets retain8.
All three uses change consistently: retirement's threaded-count check, owner
free and threaded free. No bucket/class layout change, CAS/list ownership,
atomic ordering, threshold for GC, cache trimming or benchmark edits.

The half-capacity bound matters: when all C objects have been freed across the
owner/threaded lists, at least one count is >=ceil(C/2). Thus split3/4 cannot
strand a fully free capacity7 chunk. Existing transition synchronization still
performs publication; this arithmetic is not a replacement for its protocol.

## Actual frg regression and rebuild

Spark1 tests use the actual header/pool with a real mmap counting policy based
on the upstream tests; no model allocator or benchmark substitution. Pinned
LLVM19 compiles the native ARM Linux host test. Baseline12 and corrected13 use
identical test/policy/compiler commands except their overlay header. Evidence
retains separate baseline-failure and corrected-success records:

* 32768 owner-only7, remote-pool-only7, mixed3/4 and mixed4/3 frees: baseline12
fails bounded reuse on the second chunk; corrected13 uses exactly one chunk
through16rounds in each scenario.
* Remaining live objects retain their full contents before each retirement.
* 16384:15objects fit one chunk;7frees remain below threshold8 and need a second
chunk, while the eighth free permits reuse without a third. Both headers pass.

Remote-pool tests exercise the actual threaded-free atomic/list path from a
second pool; they do not claim a concurrent scheduler/race stress test. No
concurrency protocol was changed.

After those tests passed, all50genuine libc allocator/frg header consumers plus
the bridge rebuilt consistently with the pinned ARM freestanding compiler,
sysroot, TP/ABI flags and accepted fine sections. All50 and the bridge select
both copied headers.34libc members differ; all unselected members, ARM stat
member/header and all75other archives remain unchanged. Diagnostic12 GC archive
and all diagnostic source/counter behavior are byte-identical, enabling direct
comparison. No new unsafe code, guest ABI or runtime stub.

## Frozen artifacts

Spark1: /home/crab/Projects/AluminOS-cxx-arm/inputs-13

Spark3: /home/crab/Projects/AluminOS-cxx-arm-activation/inputs-13

Adopt libc and rebuilt bridge together; retain GC12:

| Artifact | SHA256 |
| --- | --- |
| libc.a | a1eeb7ab5bb36d44465ea065d0c0deae31091a980c1f062c8a26444238edf823 |
| allocator-bridge.o | b328fd42568d144b6c81c9989475d7169db033e07a695ee7c614a273692ef306 |
| liblagom-gc.a (unchanged12) | 87d3e1b87b508cf02bc66ed5201e105152cd49cad4ce94ccfc497354acf7d7db |
| inputs-manifest.json | b102284cebecb314e92907092c2119fbfc8f52e11428b79e4c9a7d3eadc70cdd |

recipe/test.py reproduces both regression variants; prepare.py builds a new
closure from preserved inputs12; verify.py checks header/member/raw-logger
invariants; deploy.py preserves Spark3 inputs12 and installs exactly the pinned
closure in inputs13. source.lock.json and evidence include exact source,
compiler-input, command, test, member and artifact identities. Full objects and
logs remain Spark1 /home/crab/Projects/AluminOS-cxx-arm/refresh-13 and
reactivation-13-tests. Original inputs/active activation locks are untouched.

Host regression success does not prove benchmark completion or in-place
recovery of already stranded chunks. Parent owns fresh guest adoption and
interpretation of unchanged diagnostic12 counters. No guest was run here.
