# Numeric frame-pool measurement

This standalone host harness imports the actual `aluminos-memory` crate by path.
It does not copy/reimplement the algorithm, allocate physical RAM, establish
mapping authority, or compare with Linux's physical allocator. Kernel source is
unchanged by this measurement task.

The first Spark1 attempt was blocked because no Rust compiler/rustup was
discoverable. No toolchain was installed. After the parent explicitly authorized
Spark3 following completion of its browser measurements, the harness built and
ran successfully in `/home/crab/Projects/AluminOS-runs/run.Bh0VM1VO`, using the
existing pinned compiler, one build job, a separate `target/frame-pool`, and
CPU0 affinity. Compilation finished before timing. Kernel/memory hashes matched
the original identity record. All 24 correctness cases passed. Evidence retains
the original Spark1 blocker, compiler/build/environment/process records, 504 raw
samples, and per-case medians and quartiles in `evidence/summary.json`.

The measured matrix is 1/64/512/4096 live one-page leases, one free tail versus
alternating one-page free holes plus a tail, and 1/16/256-page allocate/drop
pairs. Each case uses 3 warmup trials, then 21 recorded trials of 256 pairs.
Construction, fragmentation, CSV output, availability checks, nonoverlap checks,
and complete-capacity restoration checks are outside the clock. The measured
loop includes allocate, inspecting the numeric range via black_box, and drop.
For fragmented 1-page requests first fit uses the first hole; larger requests
scan past undersized holes to the tail. These are intentionally different
first-fit paths and must be reported separately. `partition_extents` in CSV
records actual metadata occupancy, not merely live leases.

The build command was:

```sh
CARGO_BUILD_JOBS=1 CARGO_TARGET_DIR=target/frame-pool \
  cargo +nightly-2026-10-26 build --release --jobs 1 \
  --target aarch64-unknown-linux-gnu \
  --manifest-path tests/mapping-performance/frame-pool/Cargo.toml
```

`evidence/spark3-run-command.txt` records the run command. The compiler was
rustc 1.101.0-nightly (76456a688, LLVM 23.1.4), host aarch64 Linux. Spark3's
existing services remained running; this was a single ordered run, not an
isolated hardware comparison. No compilers appeared in the immediate pre-run
process inventory. Samples are aggregate allocate/drop pair times, not separate
allocation/free timings or individual-operation tail latencies.

Median nanoseconds per allocate/drop pair:

| Live | One free tail, 1 / 16 / 256 pages | Fragmented, 1 / 16 / 256 pages |
|---:|---:|---:|
| 1 | 18 / 18 / 18 | 18 / 18 / 18 |
| 64 | 222 / 223 / 212 | 241 / 492 / 494 |
| 512 | 1464 / 1464 / 1465 | 1736 / 3645 / 3651 |
| 4096 | 11510 / 11509 / 11512 | 13751 / 27871 / 27893 |

At 4096 live leases the free-tail pair costs about 11.5 microseconds;
fragmentation raises the larger-request pair to about 27.9 microseconds.
From 512 to 4096 live leases (8×), these paths increase approximately 7.6–7.9×.
Page count barely affects the free-tail result; metadata occupancy and first-fit
path dominate this numeric-only workload. This establishes a material linear
scalability cost in these host cases and supports evaluating a metadata redesign
before adoption at high occupancy. It does not select a replacement design or
establish application-level importance.

Source inspection shows allocation scans partition entries and drop searches
for its lease then coalesces the entire partition. The measured scaling is consistent with those loops. These host numeric timings
cannot establish guest
allocator authority, guest/browser speedups, or benefits from a particular
replacement design.

Retained source excerpts use a `.txt` suffix; bytes and original-path hashes are unchanged. They are evidence, not a second compiled crate or a source-policy exemption. Full original source is also frozen in run.Bh0VM1VO target/xtask/logs/run-1793125280406765104-654444/source with its manifest.

## Indexed implementation

Primary after-change evidence is `indexed-final/`: source hashes were captured
before execution and verified afterward; compiler and binary hashes accompany
504 raw samples. At4096live, one-tail pairs are~34ns and fragmented larger pairs
~669ns, compared with11.5µs/27.9µs before. Single-live pairs increase18→34ns.
The fixed metadata footprint doubles (48-byte stable node). The first indexed
run is preserved separately in `indexed/`, but lacked a retained preformat source
hash; it is exploratory, not the primary comparison. The source-hashed rerun
closes that provenance gap without combining samples. Guest mapping/frame
acquisition passes in run.HLOSvoYV; full browser verification remains separate.
