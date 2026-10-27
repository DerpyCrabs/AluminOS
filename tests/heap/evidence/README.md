# Recorded verification, 2026-10-26

Runner: Spark 2, `/tmp/aluminos-heap.uvbu5WsA`.

- Red: newly added growth tests against old production heap: rustc exit 1,
  19 missing-API errors. No source implementation preceded this run.
- Green: final ten host tests, 10 passed / 0 failed, 0.07 s, eight threads.
- Actual x86 kernel link with the isolated parent hook: exit 0, 10.15 s,
  `CARGO_BUILD_JOBS=8`, `cargo build -j 8`, nightly-2026-10-26.
- `file` and `readelf -h`: statically linked x86-64 EXEC, entry
  `0xffffffff800017c0`; no guest execution.
- Unsafe counts via the repository's comment/string-masking policy helper:
  heap 7, adapter 2, tests 13, historical freestanding wrapper 0.

SHA-256 of verified artifacts:

```text
ba4d1e5f33997003089c855c2c08cedc5835d5b925cfe2dd8f66887ae52290f6  kernel/src/heap.rs
d4bab76e9f0a3f089a1f02a1a88aa7a03a92c5bad44fad1f4526e9aece1a0f92  kernel/src/heap_growth.rs
bb469a7cae45df80196be35239d3a7c23c1e46c8ec2e1c48798f52868eac7c4c  tests/heap/tests.rs
9206dca0e6f5d1f873d033af1d94ea90da96497fd14a922fd8531764c6dc1a47  target/x86_64-unknown-none/release/aluminos-kernel
```

`x86-link.log` is the complete compiler/link output, including existing warnings.
No ARM, local builds/tests, QEMU, agents or commits were used for this tranche.
