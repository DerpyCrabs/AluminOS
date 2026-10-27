# Fresh table identity index

The Speedometer guest reported 8,640 maps / 75.8 seconds, with 2,320 live
mappings and 273,054 pages. Last-map phases were approximately 5.4 ms preflight,
7 ms publication and 2.1 ms final inspection. These measurements motivated the
change; they do not establish how much time any individual loop consumed.

`kernel/memory/src/tables.rs` previously checked each physical identity against
all earlier identities, both in every fresh inspection and in extension
preflight. The latter queries the entire arena, including unused future table
slots: at 2,048 slots this required 2,096,128 equality comparisons per plan.
Child-descriptor resolution additionally scanned the allocated identity list.

The private `IdentityIndex` sorts original numeric table IDs by their freshly
queried physical addresses. Adjacent equal addresses still return Allocation;
resolution binary-searches the same addresses and rejects any result outside
the current allocated prefix. The by-ID address array and all existing physical
queries remain. Extension preflight still queries every arena slot. The index
is local to one operation/inspection, never retained in a verified table or
publication plan. All descriptor reads, expected-old checks and all three
publication inspections remain unchanged. No unsafe code was added.

The added index is `[usize; P]` plus one usize: 16,392 bytes at P=2048 and
32,776 bytes at P=4096 on a 64-bit target. This is its representation size,
not an assertion about compiled frames or nested peak stack usage. The parent
must audit the integrated optimized kernel frames before guest adoption.
Bootstrap preflight validates its own temporary index; construction separately
builds an index for resolution. Invalid inputs can now complete the identity
query sequence before reporting a duplicate, but still fail before writes.

Spark1 used pinned nightly-2026-10-26, CARGO_BUILD_JOBS=8, offline:

```
cargo test --offline --manifest-path kernel/memory/Cargo.toml --test identity_index --test canonical_runs --test extensions --test removal --test tables --lib
```

All 36 tests passed. Two new private helper tests cover unsorted identities,
preserved original IDs, unknown addresses, future/unallocated IDs, duplicates,
missing identities and bounds. Two new production-ARM integration tests cover
nonmonotonic identities, every future arena identity being queried, last-slot
duplicate rejection, successful publication, and changed physical identity
rejected before the publication callback. Existing tests retain fresh raw-word
coverage, first/middle/last corruption, no-op publication rejection, both
encoders, aliases and exact removal. After strengthening failed-plan query
coverage and formatting the new test file, only the affected two integration
tests plus five library tests were repeated; all passed.

Exact logs and source hashes are in evidence/. No guest or performance claim
was made by this task. Overlay write lookup and manifest lookup were deferred.
