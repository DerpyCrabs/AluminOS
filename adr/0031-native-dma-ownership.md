# ADR0031: paired native coherent DMA admission and ownership

Status: implemented, isolated host tests and both real kernel link fixtures;
launch provenance/driver integration and guest DMA acceptance remain parent work.
2026-10-26. Extends ADR0028 and the authentic namespace addendum.

## Admission

Both architectures expose the same `arch::dma::{Domain,CpuBuffer,DeviceBuffer,
Direction,Error}` facade. Constructors and state fields are private; domain and
buffer states are affine. `Domain::admit(&Device, board::dma::Platform)` borrows
the genuine exclusive PCI owner, calls its DMA preflight, obtains the authentic
root and requester, borrows `namespace_dma`, and evaluates fresh PendingDomain
evidence from the authentic interpreter's retained tables. Public numeric
PendingDomain or DmaTables cannot be supplied to admission. ITS DeviceID remains
interrupt evidence; mapping never reads it as a memory address.

Actual platform contracts live exclusively in the two board `dma.rs` modules.
There is no generic ISA or CPUID identity-DMA policy. The initial contract covers
reviewed QEMU 8.2.2 `virt`/`q35` built-in emulated virtio devices directly on
segment 0, bus 0, without translation, passthrough, vhost/user backends, bridges,
hotplug or firmware reconfiguration. The exact reviewed executable (including
the q35 timer patch) and full launch allowlist must be bound by the parent's
trusted boot-module validator BEFORE calling unsafe `Platform::from_boot_contract`.
A compile-selected board, familiar firmware string, public bool, absent IOMMU
property or matching PA is insufficient. Missing/invalid provenance must reject.
This is a bootloader/harness trust contract, not cryptographic hardware attestation.
Unknown hardware has no admitted constructor.

The constructor obtains DmaTables from `Interpreter::dma_tables`, independently
queries authentic IVRS presence using `Interpreter::has_table`, and rejects
DMAR/VIOT/IVRS. ARM requires IORT, whose complete supported ITS-only graph is
validated by ADR0028; x86 rejects IORT. Unknown/unreported remappers are excluded
by the exact reviewed launch inventory, not by treating these four signatures as
a universal remapper enumeration. Table lookup/validation errors are failures.

The QEMU contract requires composed namespace translations to agree with its
direct memory path (nonzero translation is rejected). Composed windows still
constrain each complete allocation. Missing `_DMA` obtains an aperture only from
the board proof. `_CCA=false` fails; x86's absent-CCA coherent default is applied
only inside q35's board contract. ARM needs positive firmware/IORT coherence plus
the separately established coherent platform path.

The board's `[0, 2^40)` aperture is a conservative supported software restriction
on QEMU's system-memory DMA address space, not an inferred physical CPU width or
universal host bridge aperture. Genuine Pages further restrict it to actual RAM;
firmware address width, namespace windows and device mask intersect it. RAM above
this software limit is simply unsupported for this mapper.

## Ownership and ordering

`map_owned` consumes genuine Pages. FrameOwner already checked exclusive usable
RAM under retained Active mappings: ARM Normal WB/shareable and x86 effective WB
through PAT/MTRR/alias validation. No forged NumericFramePool lease or VA-to-PA
cast enters this path. Full nonempty extents, wrap, inverse translation,
aperture and last-byte mask/width are checked before the narrowly unsafe
`DmaAddr::from_admitted_mapping` authority producer. Noncontiguous masks fail.

CpuBuffer lends slices; `publish(self)` ends all such borrows and creates
DeviceBuffer, which exposes no Rust references into its bytes. DeviceBuffer
retains Pages in ManuallyDrop and only exposes bounded, aligned unsafe volatile
u16 queue control operations. These operations require the driver's field-level
ownership protocol. A driver must validate completion IDs/lengths; this layer
does not invent a completion token from a numeric used-ring index.

ARM publication uses `dmb oshst`, completion observation/acquisition uses
`dmb oshld`, and queue availability before doorbell uses conservative `dsb sy`.
The asm has compiler memory effects (no `nomem`). x86 uses conservative `mfence`
for all three operations. Coherence avoids cache maintenance, never ordering.
The caller must invoke `before_doorbell` after its availability store and before
MMIO notification. No noncoherent, WC or non-temporal path is supported.

`reclaim_quiesced` is unsafe until a device-specific owner proves that this exact
requester can no longer access ANY byte of the buffer. A data descriptor may be
completed while the queue allocation remains device-owned. Queue release needs
completed reset/quiescence, not merely a changed used index. Copied DmaAddr values
must not be resubmitted while CPU references exist. Direction is retained as
protocol metadata; coherent synchronization is conservatively identical for all
three directions.

Dropping DeviceBuffer, including on errors/unwind, leaves its genuine Pages
allocation occupied forever. No allocator release or implicit device reset occurs.
The boot FrameOwner is one-shot and its numeric pool drop cannot reacquire RAM;
PCI Host claims and ACPI backing are already permanently retained. Domain metadata
may end, but it cannot change/revoke this immutable board DMA path. This finite
quarantine trades RAM for safety. There is no scheduler, IOMMU driver, hotplug,
noncoherent cache implementation or generic busmaster/reset API in this tranche.

## References

Normative semantics:

- [ACPI 6.5 §§6.2.4, 6.2.17, 6.4](https://uefi.org/sites/default/files/resources/ACPI_Spec_6_5_Aug29.pdf):
  DMA translation resources and inherited coherence; absence is not platform proof.
- [Arm architecture reference DDI0487](https://developer.arm.com/documentation/ddi0487/latest):
  DMB/DSB access type and shareability ordering. Existing native ITS TableMemory
  already uses the same outer-shareable publish/acquire pairing.
- [Intel SDM, volumes 2/3](https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html):
  MFENCE, PAT/MTRR effective memory types and coherent WB ordering.
- [Virtio 1.2 §§2.7, 3, 4.1](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html):
  descriptor/available publication, used completion and device reset obligations.

For a software-defined board, the reviewed implementation additionally specifies
its memory path. [QEMU 8.2.2 pci_device_iommu_address_space](https://github.com/qemu/qemu/blob/v8.2.2/hw/pci/pci.c#L2489-L2543)
selects system address_space_memory when no IOMMU path applies;
[GPEX](https://github.com/qemu/qemu/blob/v8.2.2/hw/pci-host/gpex.c#L73)
and [q35](https://github.com/qemu/qemu/blob/v8.2.2/hw/pci-host/q35.c#L44)
provide the reviewed root implementations. These are software platform contracts,
not evidence that an arbitrary physical ARM or x86 host uses identity DMA.

## Verification and integration boundary

Isolated Spark3 directory `/home/crab/Projects/AluminOS-runs/native-dma.Prn6aeok`,
nightly-2026-10-26, CARGO_BUILD_JOBS=8. Red: focused host tests fail because the
production DMA module does not yet exist. Green: six focused production-helper
and contract tests pass: translation/full extent, mask/aperture endpoints,
empty/wrap/invalid width, ambiguous/underflow translation, paired real barrier
source and every combination of prohibited firmware remappers for both boards.
No host test fabricates Pages, Device, Platform or private PciRoot. An isolated
negative production compile additionally attempted to keep `as_bytes_mut()`
live across `publish(self)`; rustc rejected it with E0505. The temporary invalid
function was removed after recording `borrow-reject.log`.

Both actual release kernel targets link with the production modules, genuine
FrameOwner/Host APIs and architecture assembly. Two parent wiring defects were
found by these builds: forbid(unsafe_code) rejected the narrow unsafe DmaAddr
producer, and exports inserted before arch inner docs caused E0753. The isolated
fixture corrected those existing-file integration details; parent owns their
local fixes. No local build/test, Spark1, QEMU, commits or additional agents.

This verifies compiled ownership APIs, not actual busmaster DMA. Parent still
owns trusted launch-module generation/validation, PCI busmaster integration,
virtio protocol ownership/reset proof, policy/budget and real guest verification.
Do not call the unsafe platform constructor until those launch proofs exist.
