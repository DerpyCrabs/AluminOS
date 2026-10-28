# Disabled fixed-width copy trial

Derived from the accepted pinned scalar Arm routine, with private symbols and
local labels. The selected early variant tests count==16 before endpoint
arithmetic and dispatches to one Q0 load/store. Every other length follows the
original scalar algorithm. A full 16-byte load completes before any store, so
arbitrary overlap remains valid. Only caller-saved Q0 is added; FP/ASIMD
admission and cooperative preservation use ADR0101's existing platform contract.
No out-of-range access, alignment assumption, MMIO use or changed public ABI.
Upstream copyright/license and exact baseline provenance remain in upstream/.

`memory_ops.rs::SHORT_COPY_TRIAL` is false by default. The optional copy profiler
also remains disabled. Dedicated snapshots identify which configuration was used.
No Ladybird/archive rebuild is required.

First variant inserted the check after the existing size dispatch; host results
showed no 16-byte gain. Preserved in tests/runtime-performance/short-copy/late-check.s.txt.
The early variant is in short-copy-early/. Pinned Clang19, Spark1 CPU5, all guarded
and overlap checks pass. 16-byte median time ratio candidate/scalar is0.875,
with all tested alignments0.875..0.882. Other cells include regressions, notably
64KiB median1.039; no universal win or production acceptance is claimed. Both
runs retain the entire matrix and matched glibc comparison, not selected cells.
