# Allocator/font scan evidence

Runner: Spark 2 / spark-a862, `/tmp/aluminos-heap-scan.il3LMULG`.
Native host: aarch64-unknown-linux-gnu, Linux 7.0.0-1019-nvidia.
Rust: 1.101.0-nightly (76456a688 2026-10-25), LLVM 23.1.4.

`before-*` records the original unit scanner. `after-*` records the word scanner.
`plain-*-benchmark.log` repeats the font benchmark without search instrumentation.
The before/after `tests.log` covers prefix work and exact first-fit equivalence;
`free-run.log` covers the subsequently added free-run bound and mark checks.
The original free-run test stops at its failed bound, before mark checks.
`after-heap-tests.log` covers the ten unchanged public API tests.

SHA-256:

- Original allocator: `ba4d1e5f33997003089c855c2c08cedc5835d5b925cfe2dd8f66887ae52290f6`
- Changed allocator: `ff8ac0c9e2916e2aa95f22034380bfc79fdee6e7b81475f3c2ef0697376d47ed`
- DejaVuSans.ttf: `ae7b7855e115a5966d8b1b3f80f254ccc117ec86f9965e202ee2940453837280`

`allocator-change.patch` is the exact original-to-changed delta. To reproduce
before measurements, reverse it against `kernel/src/heap.rs` in a disposable
copy only, then generate the fixture in that copy. The fixture snapshots source
at generation time. For exact dependency versions, copy `benchmark-Cargo.lock`
to the generated fixture's `Cargo.lock`, then use `cargo run --offline --locked`.
Instrumentation inserts counters into an exact source copy; no production source
contains counters. `--plain` adds only the unused zero-valued report function.

All four font runs completed, with 175,174 allocations, 6,253 glyphs,
19,011,488 rounded live bytes, and zero after drop. Timing and work totals are
in the raw logs and ADR0045. Allocation-order hashes vary across processes:
Fontdue consumes a HashSet of glyph indices. Exact first-fit equivalence is
instead checked by the deterministic unit-scanning oracle.

No guest or target build was performed. Host RAM is retained only as backing
for the allocator contract; no Frames/Pages ownership is fabricated.
