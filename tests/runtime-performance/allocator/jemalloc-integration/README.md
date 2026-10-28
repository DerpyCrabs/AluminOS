# Native jemalloc integration attempts

All compilation on Spark2; all guests on Spark3 KVM, one CPU and8GiB.
The original pinned compile01 allocator archive is reused; source/header pins,
actual compiler commands and rebuilt libc consumers are in public05/runtime02.
All74 engine/dependency archives remain byte-identical to the baseline parent.

- private01 built its changed C adapter in C++ mode: not run or accepted.
- private02 corrected C mode/header provenance; run.Aas8qN0K fails the direct
  upstream oversized-realloc errno expectation. The native facade now checks
  representability and normalizes allocation failures without freeing old data.
- private03/run.g4zeJBOs reaches the final release check after workers/late frees;
  that check incorrectly forbids metadata growth. Corrected to measure actual
  release of the64MiB direct allocation, excluding legitimate metadata.
- public01 compiled, not run. public02/03 fail diagnostic entry compilation due
  to a declaration preceding stdint.h; corrected in public04.
- public04/run.5TCzNj69 passes public/private probes but fails Google loading:
  Manifest(Capacity),7977live views,41424pages. Retained under public-failed01.
- public05/run.JWlSoYpX adds ADR0112 backing pools. Public/lifecycle/direct-release
  checks pass.9000 concurrent4KiB extents use17 backing maps; alternating dirty
  reuse and remaining live content pass; complete release returns backing bytes
  exactly to baseline. Google consent renders. The diagnostic reaches its
  original120second deadline before interaction, recorded as timeout, not PASS.
- runtime01 is the unpooled production build; never run or promoted.
- runtime02/run.Cn5Bi208 has pooled backing, no counters or diagnostic hooks.
  Actual Google consent rejection, search for aluminos and scrolling are verified
  through QMP input and inspected guest images; manually stopped before deadline.
  Raw harness classification remains unverified and is retained.
- runtime02 Speedometer run.1DYxIoOw completes all480steps at28.78; final
  guest render inspected, normal QMP exit, no timeout. No performance win.
- Subsequent descriptor indexing is covered by the focused backing-pool model
  and pinned native compilation; not yet included in a guest candidate.

The original allocator Linux screening used different decay/coalescing settings;
its microbenchmark gains are not native performance evidence. Actual completed
Speedometer remains the performance gate. No default activation or commits.
