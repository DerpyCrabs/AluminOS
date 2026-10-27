# ARM opt-in static 2MiB descriptor format

`Format::with_static_blocks()` enables only bootstrap Normal ReadWrite level2
blocks. Default constructors remain 4KiB-only. Device, framebuffer, ReadOnly and
ReadExecute intentions never advertise or encode a block. Other block levels
reject. Runtime mutation still uses the ordinary page encoder; this pure format
provides no hardware activation or ownership authority and adds no unsafe code.

A supported block uses exact raw type01, a 2MiB-aligned output address within the
configured PA width, the existing Normal MAIR slot, AF, inner shareability and UXN.
Low address/reserved bits, unsupported high bits, wrong memory slots and malformed
attributes reject. Effective AP/PXN/user permissions propagate ancestors exactly
as with existing 4KiB pages. Decoding reports actual effective permissions rather
than trusting the emitter; fresh generic inspection compares them with intention.

Opted validate_span checks equal lengths, endpoint location roundtrips, same root
and both physical page endpoints. Range types already prove nonempty aligned
nonwrapping affine intervals. Each supported virtual root is one contiguous
48-bit interval and locate/virtual_address are inverse bit decompositions; valid
same-root endpoints therefore exclude every interior canonical hole. The PA mask
is one contiguous power-of-two low-bit interval with aligned page bounds, so
valid first/last page bases prove every physical byte through the half-open end.
The exclusive PA end may equal the physical-width limit. Baseline format keeps
its per-page validation; the optimized proof is opt-in only.

Primary ARM-maintained descriptor basis: Trusted Firmware-A v2.14.0, commit
`1d5aa939bc8d3d892e2ed9945fa50e36a1a924cc`, annotated tag
`4b36a44be6f40ff233d9aa00389dc382ca0ba96d`:
[translation-table definitions](https://github.com/ARM-software/arm-trusted-firmware/blob/1d5aa939bc8d3d892e2ed9945fa50e36a1a924cc/include/lib/xlat_tables/xlat_tables_defs.h).
It defines block01, page/table11, level2 shift21, AP/AF/shareability/PXN/UXN fields,
and cites Arm ARM issueB.a D4.3.3 for descriptor attributes. The exact header,
SHA256 and tag metadata are retained here; no OpenPGP validation claim is made.
The implementation deliberately supports a narrower fixed 4KiB/48-bit EL1 regime
than all architectures/extensions described by that upstream header.

Six focused tests pass on Spark1 in an isolated workspace using the production
memory crate and ARM paging source, with maximum8 jobs. Remote retained root:
`/home/crab/Projects/AluminOS-arm-static-blocks/`. tests.log records the final run
against the generic core's corrected4KiB walker fast path. source.sha256 pins the
exact source snapshot. Compiler identity is retained; no local tests/builds.

Tests cover default versus opted policy; descriptor type/alignment/all supported
PA widths/full-end boundary; reserved bits and AF/SH/UXN; unsupported leaf kinds;
ancestor RW/NX/user equivalence; canonical holes/root crossing/PA overrun; baseline
versus optimized boundary samples; and a large affine interval without per-page
iteration. Actual production Format plus generic build/fresh verify maps512
4KiB-equivalent pages using one block/four tables, versus zero blocks/five tables
under baseline format. No live mutation, hardware switch or guest acceptance was
performed. Parent owns the final bootstrap-only opt-in and guest audit.
