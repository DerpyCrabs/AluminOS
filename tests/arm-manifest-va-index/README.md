# Per-inspection immutable intention index

Speedometer reported 7,808 maps / 53.98 seconds, 2,246 live mappings and
266,682 pages; last map 13.5 ms. This change addresses lookup comparison
complexity, without attributing a measured percentage to this particular work.

`ManifestLookup` in `kernel/memory/src/tables.rs` now collects borrowed immutable
Mapping references into a bounded array and sorts the initialized prefix by
unsigned VA start. A prior-intention hit retains its original constant-time
contains check. Misses find the last start <= queried VA with binary search,
then still require contains: exclusive ends and holes cannot become coverage.
References provide O(1) retrieval; there is no iter.nth scan. Manifest insertion
order and public API remain unchanged. Sorting occurs once per inspection.
The private Manifest invariant already forbids overlapping virtual ranges.

The index is created from that inspection's borrowed manifest, never stored in
VerifiedTables or a plan. It retains no hardware state. Physical identity
queries, descriptor reads, permission/address checks and every existing
inspection/publication stage are unchanged. Address comparison uses raw u64
values, preserving high-half ordering and exact lookup behavior; architecture
canonical-address validation remains in the existing encoder path.

Compared with the previous manifest-reference plus hint, the representation
adds N*8 bytes on the 64-bit target (32,768 bytes at N4096). This is not a claim
about compiler stack layout or nested peak usage; parent owns the integrated
optimized stack audit and guest adoption. No unsafe code or overlay change.

Spark1 pinned nightly-2026-10-26, offline, CARGO_BUILD_JOBS=8:

```
cargo test --offline --manifest-path kernel/memory/Cargo.toml --lib --test manifest_index --test canonical_runs --test identity_index
```

All 15 checks pass: six library tests, six canonical-run tests, two physical
identity tests and one new ARM integration test. The new unit test compares
64 scrambled high-half VA intentions with the prior linear lookup oracle at
starts, interiors, ends and holes in reverse order. Existing unit coverage
retains the prior-intention hint, empty manifest and adjacent boundaries.
The integration test uses non-insertion-order adjacent intentions, both ordinary
and canonical-run decoding, explicit full descriptor-read and fresh physical
query counts across repeated inspections, mutation rejection and restoration.
Existing canonical tests cover holes, permission/intention boundaries, ancestor
restrictions, corruption and no-op publication. Only the new test file was
formatted afterward; no behavior changed. Source pins/log retained in evidence.

No guest was run and no performance improvement is claimed by these host tests.
