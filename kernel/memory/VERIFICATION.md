# Memory foundation evidence

This crate currently has no kernel runtime consumer. These checks do not prove
owned page-table activation, 4 KiB-only active mappings, or removal of any hack.

Execution: spark-3, `/home/crab/Projects/AluminOS-memory-foundation`, isolated
standalone crate, nightly-2026-10-26. No local builds or tests.

Address/range tests were introduced against an empty library and failed on
missing imports; implementation passed three runtime and two compile-fail tests.
Manifest tests likewise first failed on missing manifest API; implementation
passed four additional runtime tests. Both freestanding targets compiled.

On 2026-10-26 the review's read-only alias condition gained a regression test:
`read_only_physical_storage_cannot_have_a_writable_alias`. Before the fix,
`cargo +nightly-2026-10-26 test --test manifest` failed its insertion assertion
(4 passed, 1 failed). After rejecting mismatched writability across physical
aliases, the following commands passed:

```
cargo +nightly-2026-10-26 test
cargo +nightly-2026-10-26 build --target aarch64-unknown-none
cargo +nightly-2026-10-26 build --target x86_64-unknown-none
```

Eight runtime tests and two compile-fail doctests passed. Alias rejection is
checked in both insertion orders; compatible RX/RO aliases remain permitted.
This is a deliberately strict bootstrap policy: a read-only view of writable
physical storage is rejected, so the manifest cannot imply physical protection
that another alias bypasses. It does not manufacture ownership capabilities.

The generic builder's separate verification record will describe its tests.
Production encoders, trusted arena ownership and actual dual-target takeover
remain outstanding and require independent review.

## Linked image boundaries

The parent added `scripts/test-kernel-layout.py` and exported page-aligned
requests/text/rodata/data/image bounds from both linker scripts. The checker
reads the actual ELF headers and symbol table: four exact permission-matched
LOAD extents, contiguous classified coverage, and coverage/permissions of every
allocated section (including orphans).

Red evidence: on spark-3, checking the accepted bootstrap ELF from
`run.xp38qFGE/.../build/aarch64/pass/cargo/aarch64-unknown-none/release/aluminos-kernel`
failed with `KeyError: '__requests_start'`. An initial checker header-parsing bug
was corrected before this regression result; that earlier failure is not red
implementation evidence.

Green focused evidence: in spark-3 `~/Projects/AluminOS-layout`, build each kernel
with `cargo build -p aluminos-kernel --release --target TARGET`, then run:

```
python3 scripts/test-kernel-layout.py \
  target/aarch64-unknown-none/release/aluminos-kernel \
  target/x86_64-unknown-none/release/aluminos-kernel
```

Both passed. The normal xtask build now runs this check before packaging the ELF.
A subsequent aggregate matrix attempt captured the concurrently introduced
builder red test before implementation; both host phases failed on the missing
`aluminos_memory::tables` module. No guest ran in that attempt. Evidence remains
in `target/remote-evidence/spark-3/run.8MpXf000/session.log` and
`target/remote-evidence/spark-2/run.e70k8x0s/session.log`. This is not a successful
matrix and does not replace the required stable-source rerun.

## Retained boot-map policy

`src/boot.rs` constructs numeric mappings from explicitly classified page ranges.
It omits holes/reservations and unused framebuffer/modules, requires complete
RAM coverage of the contiguous image, splits HHDM image aliases at each section,
and leaves text/rodata aliases read-only and NX. It does not discover, reserve or
activate physical memory; the trusted boot adapter still owns those obligations.

On spark-3 in `~/Projects/AluminOS-boot-manifest`, first running
`cargo +nightly-2026-10-26 test --test boot_manifest` failed because `boot` did not
exist. After implementation and correcting an explicit integer type in the test
closure, three tests passed: sparse classified coverage/permissions, image
layout and complete RAM coverage, and rejection of overlaps/overflow/virtual
collisions/capacity exhaustion. The image's initial four mapping classes match
the exported linker boundaries. Architecture canonicality/physical width are
checked subsequently by the production builder backend, not guessed here.

Final integration: see `../../audits/2026-10-26-memory-matrix.md`. The stable normal
matrix passed on ARM/KVM and x86/TCG, including all 30 memory runtime tests,
2 doctests, linked-image checks and the diagnostic verifier. An intervening
x86 orphan-GOT layout failure was caught by the ELF test and fixed in both
linker scripts. This remains preparatory evidence, not active-table takeover.
