# Native mapping benchmark

Run on Spark3 with `scripts/remote.sh run --target aarch64 --case mapping-benchmark --timeout 600`.
This authenticates the existing 8GiB/1CPU ARM/KVM browser image and resources,
then invokes genuine `NativeServices` mapping methods on the registered initial
owner stack before TLS publication, C++ constructors or Ladybird entry. It does
not start the HTTPS fixture or claim browser acceptance.

Four target sizes (4KiB,64KiB,1MiB,16MiB), three total live mapping counts
(1,64,512 including the target), three warmups and 21 measured trials are fixed.
Background mappings are live materialized 4KiB views. Each trial records seven
JSONL operations with guest monotonic nanoseconds. Serial writes occur after all
timed operations. Eager map already allocates and zeros physical backing; its
cost must not be equated to Linux's lazy `mmap` reservation. Materialization
reads zero and writes one zero byte per page; the independent full roundtrip
reads and writes every byte. Alignment, length and page contents are verified;
permission transitions check the lease state and readable contents, but this
benchmark explicitly does not establish hardware permission fault enforcement.

The caller masks IRQs and no foreign threads have started; raw volatile accesses
are bounded by affine live leases, pointers never escape, and access stops before
protection changes/reclamation. Normal serial exit and QMP guest-shutdown are
required in addition to the exact 2016-row trial matrix. Warmup rows have trial
-3,-2,-1; measured rows have trial0..20. Keep raw records and configuration from
`target/remote-evidence/spark-3/run.*/logs/` for before/after comparison.
