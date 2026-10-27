# Native baseline

Fresh immutable Spark3 tree `/home/crab/Projects/AluminOS-runs/run.gAhxka0F`,
invocation `run-1793121472868118264-4122173`; standard command exited0.
8GiB/1CPU ARM/KVM, pinned nightly2026-10-26, four compile jobs.
Native mapping implementation precedes table-index optimization. Exact source
manifest, browser/image/QEMU/firmware hashes and launch command retained.
Full source snapshot remains read-only in the remote invocation `source/`.

2016 raw rows include three warmups and21 measured trials per cell/operation.
Summary excludes negative trial IDs; p95 uses nearest rank. Native eager map
includes physical allocation and full-page zeroing. This is no browser or
hardware permission-fault acceptance. Stage aggregates include startup mappings.

Earlier run.HsvVEQbX is a separate diagnostic: complete guest matrix but
periodic architecture serial output contaminated timing, and the wrapper's
browser startup verifier correctly failed. It is retained under
`target/remote-evidence/spark-3/run.HsvVEQbX`, not used for comparison.
