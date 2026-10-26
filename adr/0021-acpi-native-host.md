# ADR0021: Full uACPI with a permanent native Host boundary

Status: accepted for the finite sole-bootstrap-thread native Host, namespace/root and ECAM tranche on both targets; see the native ACPI acceptance audit.
Date: 2026-10-26. Depends on ADR0012 steps 1–3 and the interrupt/timer work.

## Decision

Compile all 18 interpreter/resource/event translation units of pinned uACPI
`c0edecef62bcac6ce3f783540099190bafadadda`, using builtin strings, sized frees
and native memory-access callbacks. No barebones/reduced-hardware build,
interpreter fork, upstream changes, POSIX types or success stubs. The existing
vendor table-installation-error patch is unchanged. No kernel/arch/policy edits.

Keep `Acpi`, all existing getters/types, the permanent 16 KiB early metadata,
allowlist and original table mappings. `unsafe Acpi::start_interpreter` requires
an installed real Host and checked early reservations. It calls the supported
`uacpi_initialize` → `uacpi_namespace_load` → `uacpi_namespace_initialize` chain,
without clearing globals, repeating early setup or setting NO_ACPI_MODE. Normal
q35 SCI registration and real waits are therefore required. A missing Host
returns `Error::Uacpi(14)` before consuming the transition. Once C is entered,
transition is one-shot even on failure. Dropping the session never deinitializes.
The upstream initialize failure path can internally reset C state; that is not a
wrapper restart. Retained table unmaps remain no-ops, preserving early Rust
borrows even in that cleanup. Host allocations and dynamic mappings are released
normally by upstream cleanup; remaining services/resources must stay alive.

## Frozen native surface and ownership

The exact Host API is [host.rs](../firmware/acpi/src/host.rs); its caller,
IRQ-context, quiescence and lifetime obligations are specified in
[INTERFACE.md](../firmware/acpi/INTERFACE.md). It is an unsafe `Host: Sync` trait,
installed once by permanent reference. All methods are required. Typed identities
separate PCI devices, I/O ranges, semaphores, spinlocks, IRQ registrations and
preallocated work items. C handles, callbacks and upstream structures stay in
firmware adapters. `InterruptHandler::invoke` and `Work::run` expose native
encapsulated closures, with explicit unsafe lifetime/context obligations.

The initial platform is sole CPU, not automatically race-free: SCI can interrupt
normal work. Host implementations must provide proper interior synchronization;
`Sync` cannot be justified by unchecked mutable statics or by CPU count alone.

Fallible callbacks translate native errors exactly. Unsupported breakpoint/fatal
firmware requests return UNIMPLEMENTED. No-host allocation/lock/work creation
fails, PCI/I/O/IRQ/work-completion requests report NO_HANDLER and leave output
parameters untouched. Infallible callbacks require the installed service or
fail-stop; they never synthesize clocks, delays, interrupt flags, work or locks.

## Frozen extraction API

[pci.rs](../firmware/acpi/src/pci.rs) (module `pci`) owns:

- `Mcfg::parse(&[u8]) -> Result<Mcfg<'_>, Error>`, `allocations()` yielding
  `McfgAllocation { base, segment, start_bus, end_bus }`, and
  `configuration_address(PciAddress, offset, Width) -> Result<u64, Error>`.
  Independent of namespace and PciRoot, so Host PCI can use it during bootstrap.
  Validates checksum/signature/length, reserved fields, bus order, 1 MiB base
  alignment, span overflow, overlapping segment/bus ranges and physical spans.
  Arithmetic is bus-zero-relative, including nonzero start buses. Access widths,
  alignment and the complete 4 KiB function extent are checked.
- `Interpreter::pci_roots(&mut self) -> Result<PciRoots, Error>` and
  `PciRoots::iter()` yield immutable bounded root descriptions. Present
  PNP0A08/PNP0A03 devices are matched via HID/CID, once per node. Evaluation
  errors propagate. `_SEG`/`_BBN` default to zero only when absent.
- `PciRoot::{segment,base_bus,coherent,windows,dma_windows}` and
  `configuration_address(mcfg, address, offset, width)`. The latter layers `_CRS`
  bus authorization onto the same MCFG decoder, with no duplicate implementation.
- `Window { kind: ResourceKind::{Memory,Io,Bus}, bus_start, length, translation }`
  and `translate(start, bytes)` check complete nonempty BAR extents. Both bus
  windows and translated CPU windows must not overlap within each resource list.
- `Interpreter::dma_tables() -> Result<DmaTables<'_>, Error>` returns retained
  optional IORT/DMAR/VIOT bytes. `_CCA` is inherited from the closest ancestor;
  values other than 0/1 fail. `_DMA` reports the local resource list explicitly.

Limits: 16 roots, 16 windows each for `_CRS` and `_DMA`; capacity errors do not
publish partial results. Supported translation descriptors are fixed positive
Word/DWord/QWord address windows. Subtractive, source-dependent, sparse,
I/O-to-memory and other resource formats fail UNIMPLEMENTED. Fixed SystemIO
consumer reservations are ignored only in `_CRS`, never treated as PCI windows.
Unknown required resources do not become successful empty windows. Invalid
extents, overflow and ambiguous overlap fail. Empty root discovery is a truthful
empty result, not evidence of a usable PCI bus.

These are numeric evidence, not mapping leases or DMA capabilities. Parent Host
must authenticate whole physical resource spans and RAM/cache/alias exclusions.
Missing `_CCA` is unknown; missing local `_DMA` does not establish identity.
Ancestor DMA constraints, IORT requester-ID graph validation and DMAR/VIOT policy
remain parent/domain prerequisites. No `DmaAddr` or verified direct domain is
minted. Root extraction has not been exercised on live AML/firmware yet.

## Verification and remaining gates

Only isolated Spark3 `/home/crab/acpi-adr0021`, at most eight jobs; no QEMU,
agents, commits or other runner use. Initial native API and PCI-address tests
were red before implementation. Focused tests verify C/Rust ABI and errors,
allocation freeing, IRQ registration failure/unregister, timeout/width conversion,
and deferred work that frees its own item. A real pinned resource decoder reads
a bounded byte fixture (no AML execution or MMIO); capacity, malformed-length and
unsupported-translation cases fail. A 43-table early fixture forces metadata
promotion, then refuses the real table mutex before hardware/AML execution:
upstream failure cleanup frees allocations while original table pointers/bytes
remain valid and transition retry is denied. Exact dynamic-map release and
permanent early-map retention are also checked. A focused existing SPCR early
fixture passes under the changed C build; unchanged parser/interrupt matrices
were not rerun.

`examples/freestanding_link.rs` forces interpreter, resources, events and all
callback paths into an ELF for both `aarch64-unknown-none` and
`x86_64-unknown-none`; this is link evidence only and must never execute. x86
requires the repository static/kernel relocation flags, not the default PIE of
an empty workspace. The initial PIE link failed accurately, then the correct
flags resolved it. See crate README for reproducible focused commands.

Parent owns actual dynamic mappings, monotonic timer/delays, interrupt routing,
SCI/deferred work, DMA proof and guest acceptance. Both finite timer/controller-initialization/display paths are accepted at
`a2517f0`; the x86 invariant-TSC advertisement was corrected without relaxing
kernel predicates. SCI, MSI-X/LPI and full Host/interpreter guests remain pending.
This library does not certify those broader gates or fabricate their services. Existing timer guests may stay frozen at
`fc2dc8e`; all prior Acpi accessors are preserved for subsequent integration.

Scoped acceptance: [native ACPI review](../audits/2026-10-26-native-acpi-acceptance.md).
Earlier pending statements describe the recorded implementation stages; the audit
and runtime record delimit the accepted final scope.
