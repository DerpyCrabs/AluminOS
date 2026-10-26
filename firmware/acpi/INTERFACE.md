# aluminos-acpi bootstrap interface

This crate is freestanding, `no_std`, heap-free uACPI **barebones table access only**.
No AML namespace, PCI access, interrupt/scheduler services, or device register I/O.

```rust
let acpi = unsafe { aluminos_acpi::init_with_regions(rsdp_phys, hhdm_offset, &validated_regions)? };
let summary = acpi.summary();
// summary.spcr: Option<SerialPort>; absent SPCR (e.g. x86 OVMF) => None.
// SerialPort { kind: SerialKind, base: u64, address_space: AddressSpace,
//              register_bit_width: u8, register_bit_offset: u8, access_size: u8 }
// SerialKind::{Pl011, Ns16550, Ns16550Subset, Other(u8)}
// AddressSpace::{SystemMemory, SystemIo}
// summary.psci: Psci { compliant: bool, use_hvc: bool }
let madt: &[u8] = acpi.madt();
let mcfg: &[u8] = acpi.mcfg();
let fadt: &[u8] = acpi.fadt();
let spcr: Option<&[u8]> = acpi.spcr();
```

`init` returns `Result<Acpi, Error>`, requires APIC (MADT), MCFG and FACP
(FADT), and accepts missing SPCR. Invalid present SPCR is an error, not a fallback.
Serial addresses are physical/device addresses: the board must validate the GAS
and explicitly map MMIO with device attributes before touching registers. Never
add the HHDM offset to a UART address merely because ACPI reports it.

## Unsafe mapping/lifetime contract

Call once during single-threaded bootstrap, before other uACPI users. Caller must
validate that RSDP and all reachable ACPI table physical ranges refer to readable
ACPI RAM, are mapped at physical + HHDM offset, remain immutable and reserved
for the kernel lifetime, and do not overlap device MMIO. Arithmetic checks are
not memory-map validation. `init` cannot infer a Limine memory map from two
integers. Limine base revision 6 maps ACPI reclaimable/NVS memory; validate ranges
against those entries and retain them, including all table pages. RSDP supplied
as a virtual pointer must be converted using checked subtraction by the caller.
The wrapper never maps/touches SPCR registers, MCFG ECAM, MADT controller bases,
or FADT control registers. Only uACPI table discovery invokes the HHDM mapper.
Prefer `unsafe init_with_regions(rsdp_phys, hhdm_offset, regions)` with
`regions: &[AcpiMemoryRegion]` (`{ start: u64, length: u64 }`). Every
uACPI map request, including nested DSDT references, must fit within one supplied
RAM range. Construct these ranges only from validated, retained ACPI RAM entries.
Range checking does not create HHDM mappings or verify page-table attributes.
A table crossing two adjacent entries is conservatively rejected. The two-argument
`init` places physical-pointer and mapping validity entirely on the caller.

`Acpi` retains read-only slices for required tables and optional SPCR. There is no
reset/reinitialization API: the permanent owner and table RAM stay alive.
Pure `parse_spcr(&[u8])` and `parse_psci(&[u8])` functions support host testing.

A failed initialization consumes the one-shot initializer too. Rust-owned, 16-byte-aligned metadata
is 16 KiB plus upstream inline descriptors; exhaustion returns `Error::Uacpi(2)`.
Strict checksum/signature checks are enabled. Malformed present tables return
errors; unknown SPCR UART kinds remain `SerialKind::Other(n)` for board rejection.
The board must validate width/access size and device-specific semantics before I/O.

Before using a SystemMemory SPCR port, the board calls
`port.validate_mmio_page(protected_ranges)` with every known retained
RAM/image/bootloader/ACPI/framebuffer range from the boot memory map. It rejects
any overlap with the entire 4KiB device page and yields `SerialMmioPage` for the
architecture mapper. This descriptor validation does not create a runtime
ownership registry: exclusive use remains the single-CPU board bootstrap's
unsafe obligation. Ordinary Reserved entries can describe device space and are
not treated as usable RAM; all other Limine memory types are protected.

## Permanent ownership and takeover integration

`Acpi` is the non-Clone successful ownership handle. It carries a private permanent
one-shot owner; table borrows exposed by its methods are tied to `&self`. Internal
static table references are justified only by this explicit permanent retention
contract. Dropping the handle does not release anything, reset acquisition, or
allow initialization again. Initialization failure also permanently consumes the
attempt, even before C runs. The acquisition gate uses AcqRel; a separate Release/
Acquire publication makes the initialized immutable callback context available.

The borrowed allowlist is copied into 256 bounded slots (`MAX_REGIONS`). The
caller's slice need not be static and may be destroyed immediately on return.
Overflow returns `Error::RegionCapacity`; empty, zero-length or overflowing
regions return `Error::Mapping`. There is no truncation or unchecked fallback.
`Acpi::retained_regions() -> Option<&[AcpiMemoryRegion]>` exposes the copied
physical reservations; `hhdm_offset() -> u64` exposes the unchanged mapping offset.
`None` is exclusively the temporary legacy two-argument `init` path, whose
reservation obligations must be tracked externally. New integration must use the
checked initializer; the legacy wrapper is also backed by the permanent owner.

The future boot-memory owner must retain `Acpi`, reserve **all** returned physical
regions (including nested DSDT/FACS backing), and preserve their immutable mappings
at exactly the original HHDM addresses throughout takeover. It must also retain
kernel-image storage containing Rust metadata/context and the pinned C globals.
This library does not classify or round physical ranges to page boundaries; the
parent must validate whole-page coverage without mapping holes. On failed init,
boot must stop or retain the same reservations: C may already hold table pointers.
No relocation, reclamation, reset, or runtime AML upgrade is supported.

The C bridge no longer owns a metadata array or RSDP variable. It receives a
pointer to Rust's permanent aligned 16 KiB storage; both RSDP and map callbacks
read Rust's immutable owned context. The pinned dependency still has
`g_uacpi_rt_ctx`, its internal table array/inline descriptors, early-access flags,
and other runtime globals. They are private, permanent, single-bootstrap state,
not independent reentrant instances. The ownership gate covers every bridge
entry from Rust; the bridge and dependency symbols are not a public caller API.
No vendor changes are needed or claimed. This does not resolve BOOT-STATIC:
parent page-table and UART ownership and takeover evidence remain pending.

## Unsafe boundary evidence

The new owner uses three small unsafe operations: writing its unique permanent
context slot, forming the owner's shared reference, and reading the published
pointer in callbacks. The latter two see fully initialized storage that is never
mutated or freed. Metadata is addressed with `&raw mut`, never a Rust reference;
only the pinned C implementation mutates that allocation after acquisition.
The existing FFI initialization call now lends that permanent pointer and length.
Firmware slice construction and C table lookup remain the existing trusted
boundary, relying on the validated immutable mapping contract above. There is
no unsafe Sync implementation, public mutable storage, reset or reclamation path.
The policy unsafe-site ceiling is not changed by this crate-only task; parent
integration must account for the added sites through normal review.
