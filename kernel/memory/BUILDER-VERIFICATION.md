# Generic bounded builder verification — 2026-10-26

Scope: finite M0 boundary remediation only. No runtime consumer, hardware activation,
production descriptor encoding, ownership takeover, milestone acceptance or policy
change is established by this evidence. Parent-owned VERIFICATION.md is separate.

## API delivered

`pub mod tables` exports safe `TableStore` and `TableEncoder` traits, `TableId`,
`Location`, `Decoded<Context>`, `LeafAccess`, `TableError`, `InspectionReport`,
`build`, `inspect`, `InactiveTables` and `VerifiedTables`.

The encoder contract uses levels 0 through 3, 512 slots per table and exclusively
4 KiB leaves. One or two roots are supported; backend geometry maps virtual
addresses to root/index paths and reconstructs virtual addresses from 48-bit byte
offsets. Decode carries backend-defined inherited semantic context. Final leaf
access must include effective readability, writability, executability, user access
and memory kind. Production backends must strictly reject unsupported/reserved
encodings and propagate ancestor permissions/attributes.

`build::<S,E,P,N>` consumes the store, encoder and validated `Manifest<N>`.
`P` bounds table metadata. Exact prefix preflight counts all required roots and
non-root tables, rejects insufficient store/metadata capacity, then validates all
required table-page physical identities for uniqueness/alignment/backend width
before the first write. Allocations are the contiguous prefix `0..allocated`.
Write/encoding failures discard the consumed partial build; no partial handle is
returned. Store Drop semantics remain the implementer's responsibility.

Consuming `InactiveTables::verify` performs independent `inspect` and returns
`VerifiedTables`. The latter exposes only copied report data and numeric root IDs.
Neither type exposes its store, encoder or mutation. The independent public
inspector accepts a store, encoder, root IDs, exact allocated count and manifest;
it reconstructs physical allocation metadata rather than trusting build paths.
It scans every reachable slot, resolves child addresses before reading children,
rejects cycles/reuse, unreachable allocations, unnecessary empty non-root trees,
illegal levels, extra/missing mappings and semantic differences. Geometry
round-trips prevent different traversed leaf paths from counting as one VA.
Matched leaf count plus exact non-overlapping manifest membership checks both
coverage directions. Recursion is limited to four levels. Intention iteration is
bounded by P*512 leaves before per-page work; prefix preflight and address lookup
use bounded linear searches (no heap, potentially quadratic in P).

These public safe traits provide semantics, NOT physical authority. Arbitrary
implementations can lie or retain mutable aliases; tests intentionally use shared
interior mutability to inject corruption. Verification does not freeze external
aliases or prove actual backing identity/lifetime. Architecture must separately
enforce trusted exclusive permanent storage ownership and hardware-updated entry
access. No safe hardware activation API is supplied. A future immutable reinspection
method can be added separately; it is not part of this change.

## Execution environment and exact commands

All compilation, formatting and test execution below ran on SSH alias `spark-3`
(hostname `spark-acb5`), in isolated `~/Projects/AluminOS-memory-builder`. Nothing
was built or tested locally or on spark-1. Initial `ssh spark3` failed DNS; the
repository-documented alias `spark-3` worked. A clone attempt found no remote
`~/Projects/AluminOS`, so the isolated directory was populated as a source snapshot:

```sh
ssh spark-3 'mkdir -p ~/Projects/AluminOS-memory-builder'
rsync -az --exclude .git --exclude target --exclude .worktrees ./ spark-3:Projects/AluminOS-memory-builder/
```

Subsequent edits were copied only to their owned source/test paths:

```sh
rsync -az kernel/memory/src/tables.rs kernel/memory/src/lib.rs spark-3:Projects/AluminOS-memory-builder/kernel/memory/src/
rsync -az kernel/memory/src/tables.rs spark-3:Projects/AluminOS-memory-builder/kernel/memory/src/
rsync -az kernel/memory/tests/tables.rs spark-3:Projects/AluminOS-memory-builder/kernel/memory/tests/
```

The focused command for each red and green iteration was exactly:

```sh
ssh spark-3 'cd ~/Projects/AluminOS-memory-builder && ~/.cargo/bin/cargo test -p aluminos-memory --test tables'
```

Observed sequence:

1. RED: seven new tests before implementation; exit 101, E0432 unresolved import
   `aluminos_memory::tables`.
2. GREEN: implement the agreed traits, builder and independent walker; 7 passed.
3. RED: add empty-subtree regression plus bounded-range, metadata-bound and
   partial-write/drop tests; 10 passed, 1 failed
   (`rejects_reachable_but_unnecessary_empty_subtrees`).
4. RED: add exact preflight regressions requested by parent; 10 passed, 3 failed.
   Additional failures: `capacity_is_preflighted_before_any_write` and
   `all_required_physical_identities_are_preflighted_before_writes`.
5. GREEN: implement exact topology/identity preflight and empty-subtree rejection;
   13 passed, 0 failed.
6. Strengthen both preflight tests with an explicit store-write counter in addition
   to unchanged sentinel contents. Format only the two owned files; final run
   below: 13 passed, 0 failed. Both preflight counters equal zero.

Final validation command:

```sh
ssh spark-3 'cd ~/Projects/AluminOS-memory-builder && ~/.cargo/bin/rustfmt --edition 2024 kernel/memory/src/tables.rs kernel/memory/tests/tables.rs && ~/.cargo/bin/cargo test -p aluminos-memory --test tables && ~/.cargo/bin/cargo check -p aluminos-memory --lib --target aarch64-unknown-none && ~/.cargo/bin/cargo check -p aluminos-memory --lib --target x86_64-unknown-none && ~/.cargo/bin/rustc --version --verbose && sha256sum kernel/memory/src/tables.rs kernel/memory/tests/tables.rs'
rsync -az spark-3:Projects/AluminOS-memory-builder/kernel/memory/src/tables.rs kernel/memory/src/tables.rs
rsync -az spark-3:Projects/AluminOS-memory-builder/kernel/memory/tests/tables.rs kernel/memory/tests/tables.rs
```

Results: 13 synthetic tests passed; both target library checks passed.
Compiler: rustc 1.101.0-nightly (76456a688 2026-10-25), full commit
`76456a688bc0ed897fa23a677d4ddb5b3fdb575a`, host aarch64-unknown-linux-gnu,
LLVM 23.1.4; repository toolchain nightly-2026-10-26.

SHA-256 of final files tested:

- src/tables.rs: `3753d48fde56fe272405bc3c89488cda702f9bb18621b79992aa51e9c4833aae`
- tests/tables.rs: `8086d032d5a47d6f12ee6aac9959040523a3a142b3c5876899d49748f337f6f3`

## Coverage and limits

Coverage: exact fit and one-short capacity, zero metadata capacity, metadata smaller
than store, whole-store dirty initialization, empty single/split roots, both root
geometries, 2 MiB / 1 GiB / 512 GiB boundaries, noncanonical VA, split-half crossing,
PA width, huge intention bounds, storage write failure/drop, duplicate physical
identities, invalid allocation/root metadata, unallocated and external children,
cycles, reused tables, unreachable allocations, empty extra subtrees, missing and
extra leaves, wrong physical address, wrong permissions/kind, ancestor execute
denial, reserved encodings and table/leaf level violations.

Descriptor fixtures are deliberately synthetic, not architecture cfgs or production
proof. Strict bit interpretation and effective semantics remain encoder duties;
an intentionally dishonest decoder cannot be corrected by generic inspection.
Production encoder tests and current shared-tree integration belong to the parent
and encoder agent. The isolated source snapshot predates the parent's subsequent
boot-module addition; the two target checks here certify the generic builder with
its initial foundation snapshot, not that concurrent integration. No aggregate
xtask, guest, actual-root walk, TLB/transition, firmware, UART or activation test was
run for this task. No takeover completion is claimed.
