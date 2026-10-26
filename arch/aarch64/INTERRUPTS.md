# Bootstrap GICv3, ITS and physical generic timer

Implementation for independent review and parent-owned guest acceptance. Not a
production uACPI handler interface: IRQ entries only count, mask wired sources,
and acknowledge. No callbacks/deferred execution are installed.

## Integration contract

Add `pub mod interrupt; pub mod time;` and the `aluminos-platform` dependency in
parent-owned files. The new platform crate has no dependencies, target dispatch,
or assembly. `interrupt::{MmioRegion<O>,TableMemory<O>}` select the architecture's
`OrderingBackend`; both tokens retain their supplied owner. Construct them only
from the parent's validated owned mappings/physical pages. The unsafe token
constructors do not discover or validate ACPI provenance themselves.

Call `unsafe Controller::initialize(distributor, redistributor)` once, on the
sole bootstrap EL1 CPU, with DAIF=1111. Supply the discovered 64 KiB distributor
and selected 128 KiB redistributor RD/SGI frames. The code checks architecture,
MPIDR affinity and system-register interface availability. Firmware/EL2 must
permit the register accesses and relinquish controller ownership. No SMP or
EL0 execution is supported. Mode changes after installation are not supported.

**EL1t is supported.** `stack_extent()` reports a permanent 16 KiB image-backed,
4 KiB-aligned exception stack. Parent must retain the entire extent RW/NX.
A stackless leaf selects SPSel=1, initializes SP via `mov sp,x0`, restores
SPSel=0 and returns; it never issues an inaccessible EL1 `MSR SP_EL1`. With
incoming EL1h it leaves the caller's live SP alone. Vector slots 1 and 5 handle
current-EL IRQs. All other slots terminate without stack access. The IRQ uses
48 bytes on SP_EL1, preserves every register it touches, and ERET restores the
interrupted mode/stack bank. Neither entry calls compiled code or touches
FP/SIMD/SVE/SME/TLS. Its counter update is bounded: the sole CPU is the sole IRQ
writer and aligned LDAR/STLR access the atomic counters with IRQs masked.

`bind(intid, trigger, Polarity::High)` accepts PPI/SPI IDs 16..1019 within the
implemented range, returns a non-cloneable `Binding`, initially masked.
`mask/unmask` apply only to bindings from this controller. The IRQ entry masks
wired sources before EOI; foreground service must clear the device and unmask.
`Binding::count()` observes atomic delivery counts. No mutable component state
is borrowed by the IRQ entry. The physical timer PPI is an exception: the entry
disables its expired compare, leaving the PPI enabled for a subsequent arm.
A stale pending timer IRQ does not disable a future compare (ISTATUS checked).

For time, bind `Gtdt::physical_el1.interrupt`, decode flags bit 0 as edge/level
and bit 1 as low/high polarity. Then call
`unsafe GenericTimer::initialize(&binding, flags)`. Low polarity/reserved flags
are rejected; bit 2 is informational always-on. Unmask the binding and call
`unsafe enable_local()` after initialization. The timer uses CNTFRQ/CNTPCT and
CNTP_CVAL/CTL. `Timer::{now_ns,arm_deadline,cancel}` uses absolute counter-epoch
nanoseconds, checked arithmetic and upward rounding. The epoch/frequency must
remain stable without wrap. Cancel cannot retract an already pending IRQ.

## ITS / LPI ownership and ordering

`Its::initialize(&mut controller, its_mmio, ItsMemory { commands, devices,
collections, itt, properties, pending }, device_id, event_bits)` is unsafe.
IORT must resolve the PCI requester to **this** discovered ITS and DeviceID.
A separate DMA-domain proof must establish coherent direct accesses; raw IORT
bytes and heap addresses are not proof. Only one requester/collection is
supported. Keep all MSI sources disabled until initialization succeeds.

Each table buffer is 64 KiB aligned, VA and PA, contiguous owned physical RAM,
Normal-WB/inner-shareable, and a multiple of 64 KiB. Minimum sizes: command
queue 64 KiB, properties 64 KiB, pending 64 KiB, collections 64 KiB; device table
must cover `(DeviceID+1)*reported_entry_size`, rounded to 64 KiB (max 256 pages).
ITT must cover `2^event_bits*reported_ITT_entry_size`; event_bits is 1..13.
All incoming allocations/mappings enter `ManuallyDrop` before hardware changes,
including failures and unwinding. There is no unsafe release/reset/reuse API.
A failed partially published initialization requires reboot.

The implementation zeros buffers before publication, checks all BASER/CBASER
and redistributor property/pending attributes on readback, enables LPIs and ITS,
and issues MAPC/MAPD/INVALL/SYNC. BASER tables are direct with 64 KiB pages;
unsupported types, indirect-only implementations, insufficient extents, unknown
cache domains or coerced attributes fail explicitly. **GIC Shareability=01 is
InnerShareable; this is not the page-table SH=11 encoding.**

`allocate_msi()` returns `(Binding, MsiMessage)`, initially LPI-masked. It issues
MAPTI/INV/SYNC; `unmask/mask` publish property bytes and issue INV/SYNC. Address
is discovered ITS PA + architectural TRANSLATER offset 0x10040, data is EventID.
The PCI transport owns MSI-X table programming and device-side masking. All
queue waits are bounded; stalls/timeouts poison the object and retain memory.
CREADR completion prevents command-slot reuse while the ITS owns that slot.

Register accesses use exact u32 or u64 volatile operations with checked bounds
and alignment. DMB OSHST publishes stores; DMB OSHLD acquires reads; DSB SY
completes publication/EOI ordering. Only independently proven coherent WB table
walkers are supported; no noncoherent cache maintenance is silently omitted.

## Specification references and acceptance

Normative [Arm IHI0069E](https://documentation-service.arm.com/static/6012f19b4ccc190e5e681252):
chapters 4/6 (acknowledgement, LPI/ITS commands), §9.9 (distributor), §9.11
(redistributor), §9.19 (ITS and table attributes). The implementation uses the
specified widths and encoded offsets, not guessed structure layouts.
[Arm exception model](https://documentation-service.arm.com/static/67ac57fb091bfc3e0a9479cc)
explains current-EL vector selection and SP_ELx on exception entry; the actual
EL1t boot evidence is recorded in [MEMORY-PROBES.md](MEMORY-PROBES.md).
[Arm generic timer](https://developer.arm.com/documentation/102379/latest/)
is the counter/compare reference. Parent acceptance must exercise actual EL1t
entry, timer arm/cancel/rearm, wired mask/EOI, and device MSI-X to ITS/LPI with
retained owned buffers. Compile, encoding and disassembly checks are not that
hardware evidence. Pending owner/domain integrations are not success stubs.


## Bounded first timer integration (`irq_boot`)

Frozen shared facade (both targets):

```rust
pub unsafe fn smoke(
    active: &mut Active,
    acpi: &aluminos_acpi::Acpi,
    image: crate::boot_memory::Image,
    entries: &[&limine::memmap::Entry],
) -> Result<Evidence, Error>;
```

`Evidence` has public `frequency_hz`, `first_count`, `cancelled_count`,
`second_count`, `cancel_elapsed_ticks` (all `u64`) and `roots: [u64; 2]`.
A successful return observed counts 1 / 1 / 2, including a real-counter quiet
interval of at least 20 ms following cancellation of a fresh 10 ms compare,
and another 20 ms quiet interval after the second delivery. Counter waits also
have a 20,000,000-iteration ceiling and delivery waits a one-second counter
ceiling; no HLT/WFI can hide a missing interrupt. Cancellation completed after
its intended deadline is rejected. No frequency is inferred from a machine name.

Call once on the masked sole boot CPU, after mapping smoke and every other
additive extension, before display borrowing. Validate the authentic *complete*
unchanged Limine map: malformed/overlapping entries anywhere fail, unknown
classifications fail, and every non-RESERVED entry excludes MMIO. Explicit
exclusions additionally cover the entire linked image, all retained ACPI regions,
and the current SPCR serial MMIO page. Display backing is excluded through the
complete framebuffer memory-map entries. RESERVED or holes alone never confer
MMIO authority: only authenticated MADT controller resources are claimed. The
caller must establish exclusive device ownership, firmware relinquishment, no
other CPU/device owner, no surviving MMIO aliases, and no DMA/remapping conflict.

The irreversible one-shot claim precedes mapping. Each discovered extent is
published in at most 32-page chunks (below the 64-descriptor journal limit), all
before controller initialization changes IDT/VBAR. Private non-cloneable tokens
carry the reservations into the controllers, whose ManuallyDrop fields retain
them permanently. The caller must permanently retain `Active`, image, ACPI and
all exception resources even after failure/unwind. Any error is fatal for this
boot; do not retry, reclaim, or continue through a poisoned mapping owner.

**Runtime limitation:** `Active::extend_mapping` compares the original takeover
controls, including IDT/VBAR. It cannot be used after this IRQ handoff, even after
local interrupts are masked again. This slice does not update that verifier.
The smoke cancels the timer, masks its controller binding, and restores the
incoming local interrupt mask on return; original IRQ tables are not restored.
`Active::claim_display` remains available after successful smoke, and the caller
may draw/present normally without creating further mappings.

Unsafe-keyword ceiling for this new module: **7** (map contract and two mapping/
token blocks, mask guard block, smoke contract and two hardware blocks).
All pure selection/range helpers confer numeric descriptions only. The new
`tests/architecture/src/irq_boot_tests.rs` contains no unsafe code. Parent owns
module/test/workspace/policy wiring and real guest acceptance. The isolated
compile fixtures include an actual smoke call followed by the display path;
compile/link and pure host tests are not evidence of interrupt delivery.

This integration never initializes ITS, allocates MSI, configures SCI, or
installs callbacks. It authorizes genuine timer interrupts only, **not full
uACPI runtime execution**. ITS/MSI still require independent DMA-domain and
IORT requester/ITS proof.

ARM-specific admission requires actual EL1t (SPSel=0), EL1, DAIF=1111 and
nontrapping permitted GIC/timer system registers. The complete permanent
`interrupt::stack_extent()` must be inside owned image RW/NX data. MADT must
identify the enabled bootstrap MPIDR and one GICv3 distributor. Use its direct
GICC redistributor or one bounded discovered GICR region (at most 16 MiB), scan
GICR_TYPER with architectural VLPI stride/Last handling, and select exactly one
matching affinity. Keep the whole region owner inside the selected-frame token.
GTDT supplies the nonsecure EL1 physical timer PPI and trigger flags; unsupported
polarity/flags fail. CNTFRQ supplies frequency; the epoch must remain stable.

Diagnostic errors preserve the backend cause as `Controller(platform::Error)`,
`Timer(platform::Error)`, `Binding(platform::Error)`, `Mmio(platform::Error)`,
`Madt(acpi::Error)`, `Gtdt(acpi::Error)`, or `Mapping(&'static str)`. The parent may print `Debug` on failure outside the
TIMER acceptance-marker namespace. No ISR logging or callback is introduced.
