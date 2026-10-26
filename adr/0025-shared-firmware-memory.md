# ADR0025: Explicit mutable firmware backing

Status: accepted scoped shared-FACS ownership and mapping on both targets.
Date: 2026-10-26.

Full uACPI uses FACS global-lock atomics through a permanently mapped pointer.
The early table-only mapping contract made all firmware pages read-only. A new
writable alias would violate the existing physical-alias policy and is rejected;
that policy remains unchanged.

Before takeover, the firmware owner must authenticate the FADT-selected FACS,
its complete retained RAM backing and page envelope, and exclude all immutable
SDT/root/RSDP bytes from that envelope. It lends no immutable FACS slice. Only
that authenticated envelope may be classified `FirmwareShared`, Normal RW/NX;
all neighboring immutable firmware remains Normal RO/NX at its original HHDM VA.
The trusted caller retains the mutable firmware owner and backing permanently.
Numeric types alone grant no ownership or access authority.

`boot_memory::prepare_with_shared_firmware` accepts the ordinary classified map
and one optional page-aligned `PhysRange`. It splits exactly one fully covering
Firmware interval and rejects missing, partial, non-firmware or duplicate
coverage. Original image-overlap, manifest capacity, attributes and alias checks
remain active. It performs no memory writes. A partial-page FACS/SDT collision is
an unsupported firmware layout until a separately reviewed mapping strategy
exists; silently granting writes to immutable tables is not an option.

This introduces a precise mutable firmware class instead of making every ACPI
NVS region writable or treating FACS as generic allocator RAM. Actual firmware
validation and Host installation are separate required gates, not claims made by
the numeric mapper.

Focused evidence, Spark3 only:
`/home/crab/Projects/AluminOS-runs/facs-map.SrLKWuE2`.
`cargo +nightly-2026-10-26 test -p aluminos-memory --test boot_inputs`:
`red.log` failed with the missing API; `green.log` passed all four tests, including
RW/NX isolation from adjacent RO pages and rejected coverage cases. No guest or
whole-takeover acceptance follows from these host checks. No new unsafe code.

## Fixed-register requests for Host installation

`kernel/src/acpi_resources.rs` decodes the eight PM/GPE fixed blocks and SMI
command byte from the validated FADT. Extended nonzero GAS addresses take
precedence over legacy fields, matching pinned uACPI `tables.c`'s
`convert_registers_to_gas`. Hardware-reduced platforms request none of these
legacy blocks. Exact byte spans and address spaces are returned as numeric
requests, never leases. Unsupported spaces, shifted/non-byte GAS fields and
invalid port extents fail. Reset, sleep and arbitrary AML operation regions are
not silently included. Native Host installation separately checks complete RAM
and existing device exclusions before authorizing these requests.

The same Spark3 snapshot retains `resources-red.log` (missing implementation)
and `resources-green.log` (two focused tests passed) from
`cargo +nightly-2026-10-26 test -p aluminos-platform-tests acpi_resources_tests`.
Both extended/legacy precedence, SMI width, reduced hardware and invalid spans
are covered; no hardware I/O was performed. This helper has zero unsafe code.

Parent runtime wiring reserves `[0x60000000, 0x70000000)` as the permanent
bootstrap Host mapping aperture. The two prior mapping-smoke pages occupy
`0x40000000..0x40002000`, guard-smoke pages `0x40002000..0x40004000`, and controller
windows remain at their architecture-owned apertures. These are virtual policy
choices, not discovered physical hardware addresses. Future application address
allocation must retain these reservations.

`acpi_guest::start` derives Host fixed-register requests from the FADT, copies
actual Runtime controller/PIC exclusions and adds serial/framebuffer exclusions.
It installs the permanently owned Host, initializes the real interpreter,
requires memory/bus windows for each discovered root, and reads that root bus's
function 0 vendor/device ID through real ECAM after root/MCFG authorization.
No response is synthesized. This is the finite initial root-bridge probe, not
full PCI enumeration or DMA-domain proof. The kernel draws panels and ends its
one-shot display borrow before transferring Active to Host; interactive display
ownership remains future work. No handler invokes foreign code from assembly:
foreground dispatch uses actual SCI delivery counters and owned deferred work.

Integrated compile evidence (not execution): Spark3
`/home/crab/Projects/AluminOS-runs/acpi-integration.4Ouy4E8J`, both
`compile-arm.log` and `compile-x86.log` succeed with the real parent main and
`test-display`. `policy-pre.log` intentionally records unregistered/new unsafe
budgets pending independent Host review. Namespace verifier RED is retained in
`facs-map.SrLKWuE2/namespace-red.log` against the accepted old ARM timer log.

Scoped acceptance: [native ACPI review](../audits/2026-10-26-native-acpi-acceptance.md).
Earlier pending statements describe the recorded implementation stages; the audit
and runtime record delimit the accepted final scope.
