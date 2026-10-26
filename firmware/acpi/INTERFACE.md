# aluminos-acpi bootstrap interface

This crate is freestanding, `no_std`, heap-free uACPI **barebones table access only**.
No AML namespace, PCI access, interrupt/scheduler services, or device register I/O.

```rust
let acpi = unsafe { aluminos_acpi::init(rsdp_phys, hhdm_offset)? };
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
`regions: &'static [AcpiMemoryRegion]` (`{ start: u64, length: u64 }`). Every
uACPI map request, including nested DSDT references, must fit within one supplied
RAM range. Construct these ranges only from validated, retained ACPI RAM entries.
Range checking does not create HHDM mappings or verify page-table attributes.
A table crossing two adjacent entries is conservatively rejected. The two-argument
`init` places physical-pointer and mapping validity entirely on the caller.

`Acpi` retains read-only slices for required tables and optional SPCR. There is no
reset/reinitialization API: uACPI's static metadata and table RAM stay alive.
Pure `parse_spcr(&[u8])` and `parse_psci(&[u8])` functions support host testing.

A failed initialization consumes the one-shot initializer too. Static metadata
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
