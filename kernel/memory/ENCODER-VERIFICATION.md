# Pure descriptor verification — 2026-10-26

Scope: new `arch/{aarch64,x86_64}/paging.rs`, their SPEC notes, and
`kernel/memory/tests/encoders.rs`. Both production sources are compiled directly
as host-test path modules without architecture cfg. No topology duplication,
activation, assembler, existing arch module edits or generic source edits.

All compilation, formatting and test execution occurred on **spark-2**
(hostname spark-a862), isolated `~/Projects/AluminOS-memory-encoders`.
Compiler: rustc 1.101.0-nightly (76456a688 2026-10-25), host
`aarch64-unknown-linux-gnu`, LLVM 23.1.4. No local/spark-1 builds or tests.

Red/green evidence:

1. `cargo test -p aluminos-memory --test encoders` initially failed because the
   production path modules did not exist (exit 101).
2. Both modules implemented against the builder's `TableEncoder` API; initial
   fixed fixtures, strict decode and boundary/ancestor tests passed.
3. Expanded suite checks constructor rejection, all unowned bits, high PAT
   selection, effective user restrictions, canonical reconstruction, both real
   formats through generic build/verify and exact/short arena capacity.
4. New CR4 CET/LASS regression failed before adding their rejection (exit 101);
   after the fix all six encoder tests passed (exit 0).

`cargo test -p aluminos-memory` also passed the then-current snapshot: 3 address,
5 manifest, 7 generic table, 6 encoder and 2 compile-fail doctests. Builder work
was concurrent; this is not evidence for subsequently changed generic code.
Final focused run after the CET/LASS fix passed all six encoder tests. Parent
owns final full-matrix integration against stabilized generic sources.

Fixed expected hex fixtures are independent of encode/decode round trips and
include table pointers, Normal RX, Device RW/NX, and PAT indices above three.
Other checks include PA width/alignment, both ARM halves versus signed48 x86,
wrong levels, blocks/huge entries, selected attribute slots, nonzero invalids,
reserved/ignored bits, AF and A/D treatment, and unsupported framebuffer/device
execute requests. Tests use no live page-table storage.

Final tested source SHA-256:

```
b2621079b1028625b4d86d7fc23f4e4c5823de390aaba0c1b1dbba8893c208e7  arch/aarch64/paging.rs
c2a7564a03cb32fbfe4d956f7db3df3c07062bea7c9e44e7c051504a9c536322  arch/x86_64/paging.rs
94fe4681a48c63f77db2168f32d5fe869649a7b74f530d10f7ec8107f85d3cfc  kernel/memory/tests/encoders.rs
```

API: each architecture exports immutable `Format`, public input `Snapshot`, and
opaque copyable permission `Context`, implementing the agreed generic
`TableEncoder`. Errors use `TableError::Geometry` or `Descriptor`.
Snapshot construction checks supplied software values; **it neither reads nor
validates actual hardware state and grants no activation authority**. x86's
uniform-WB MTRR boolean is an unproven caller assertion, not a range validator.
ARM's snapshot does not prove current EL/security/stage-2 state. Numeric PA
width does not prove implemented CPU width. Complete state/identity checking,
actual register capture and transition remain separate work.

See [ARM rules](../../arch/aarch64/SPEC.md) and
[x86 rules](../../arch/x86_64/SPEC.md) for primary citations, exact subset and
hardware-update tolerances. No guest result, takeover acceptance, BOOT-4K or
BOOT-STATIC resolution, or aggregate policy acceptance is claimed.
