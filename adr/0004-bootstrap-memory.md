# ADR-0004: Temporary scratch storage and inherited mappings

Status: historical M0 exception, superseded for memory/ownership by ADR-0006 and
[audited acceptance](../audits/2026-10-26-memory-filesystem-acceptance.md).

The first serial bootstrap retained Limine tables, including possible large/block
leaves, and relied on single-CPU static scratch storage. These were explicit
exceptions while bringing up ACPI discovery and serial output on both targets.

Both targets now construct owned 4KiB-only trees, validate real controls, switch
roots and inspect every reachable active entry against the manifest. Guest
capacity, malformed-table, write/NX and retired-alias tests pass. Table arenas
and ACPI metadata have permanent one-shot owners; the image, firmware and complete
bootloader backing remain retained. The existing console stays exclusively held.
BOOT-4K and BOOT-STATIC are therefore retired rather than extended.

Trusted boot/FFI/architecture boundaries remain explicitly budgeted and reviewed;
ordinary memory, filesystem and serial crates forbid unsafe code. This discharges
BOOT-UNSAFE for the present implementation, not future unreviewed authority.
Static arenas are permitted only under their explicit ownership/lifetime contracts.

No runtime mapping mutation, reclamation, DMA, IRQ/SMP lifetime or component
recovery is established by this decision. BOOT-ABORT remains open under ADR-0002.
