# ADR-0004: Temporary single-CPU scratch storage and inherited mappings

Status: ACCEPTED for M0 bootstrap only — see `audits/2026-10-26-bootstrap-final.md`.

The bootstrap uses one CPU, retained Limine ACPI memory, fixed ACPI metadata and
region storage, and one static aarch64 UART mapping. Initialization is one-shot;
there is no allocator, reclamation, general mapper or concurrent access contract.
The existing M0 serial bootstrap is the explicit initial driver exception; no
additional driver may build on this shortcut.
Unsafe functions document these caller obligations. Exact source-file unsafe
ceilings include unsafe attributes, declarations and blocks, including host tests.
C and assembly are separate trusted-code review surfaces, not measured by Rust
unsafe token counts.

The required policy is exclusively 4KiB pages. The bootstrap-created mapping
uses 4KiB leaves, but inherited Limine mappings may contain large/block leaves.
**The current image therefore does not establish strict 4KiB-only compliance.**
BOOT-4K expires at M1: replace and verify all active boot mappings BEFORE any
allocator, new driver or SMP work. Verifying one UART mapping or a linker page
size flag is insufficient. Do not postpone this to later M1 integration.

Static storage makes bootstrap ownership inspectable but cannot support runtime
components or multiple CPUs. BOOT-STATIC expires at the same boundary. Design
replacement mapping/lifetime interfaces and test page-table leaf sizes and device
memory attributes before removing these entries. Kernel/firmware unsafe exceptions
(BOOT-UNSAFE) also require review and isolation before ordinary native components.
No exception authorizes broad unsafe growth; increases require an ADR and review.
