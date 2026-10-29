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

`Its::initialize(&mut controller, target_rd_frame, target_affinity, its_mmio, ItsMemory { commands, devices,
collections, itt, properties, pending }, device_id, event_bits)` is unsafe.
IORT must resolve the PCI requester to **this** discovered ITS and DeviceID.
A separate DMA-domain proof must establish coherent direct accesses; raw IORT
bytes and heap addresses are not proof. Only one requester/collection is
supported. The controller stays on the bootstrap CPU; the separately owned
64 KiB target RD frame is retained by ITS even on error. Its hardware affinity
must match the MADT/MP-authenticated target. CPU0 configures it with IRQs masked,
after target startup finishes; the target cannot concurrently change its LPI
registers. This separates the notification destination from the configuring CPU.
The caller must prove the RD ownership partition and any property-table sharing
requirements; a numeric affinity or matching TYPER alone does not grant ownership.
For the native SMP path, `Running::service_destination` provides private startup
evidence. The CPU0 Host/Runtime guard consumes it through
`take_service_redistributor`: the retained full GICR mapping moves into one
bounded RD-frame token, excluding the separately owned CPU0 RD/SGI pair.
The mapping cannot issue a second lease. Consumption rechecks shutdown and
failed-CPU state, so retaining startup evidence does not bypass retirement.
The full mapping remains pinned even if the resulting token is dropped; the
other CPUs' existing SGI/PPI and startup contracts remain in force.
Keep all MSI sources disabled until initialization succeeds.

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
Table registers request inner WB RaWa and outer SameAsInner (encoding zero).
This explicitly selects the same effective WB policy while matching KVM's
outer-cache canonicalization; no field is ignored to make readback pass.
Initialization errors retain the failing phase and register values without
exposing or releasing the consumed resources.

The native SMP setup allocates these tables from actual aligned `Frames` owners,
consumes the dedicated Host ITS mapping and service RD lease, and retains ITS
inside CPU0 Runtime. It allocates one LPI, publishes the fixed AP entry binding,
then unmasks its property. PCI MSI-X remains disabled until the transport's
separate setup transaction; successful ITS setup alone does not prove delivery.

The browser SMP transport now performs that transaction on masked CPU0 using
the original Device/config lease and borrowed BARs. It bounds the entire MSI-X
table and PBA, excludes their overlap with Virtio register regions, enables
MSI-X with MASKALL, masks every entry, programs/readbacks the authentic ITS
message, assigns/readbacks RX/TX/config events, then unmasks entry0 and removes
MASKALL. Runtime handoff still revokes configuration; it creates no Send Device.
The AP entry records a destination-local atomic delivery count before the
global binding count. A read-only receipt may be copied to the worker channel;
it grants no queue, configuration or routing access. The first actual native4
pilot confirms INTID8192 delivery on CPU2 and a complete fixture page; evidence
is in `tests/runtime-performance/page-load/investigation/msix-wake01`.

IRQ entry calls no scheduler or device code. Foreground dispatcher snapshots
the new IRQ observation before comparing the old one, then wakes the HTTP wait
token on change. The worker suppresses queue notifications during bounded
service, arms/rechecks with full DMA barriers before waiting, and includes its
pre-drive IRQ observation in the atomic park predicate. Dispatcher WFI checks
its own pre-dispatch observation under the local mask. Output backpressure
suppresses notifications until completion acknowledgment; no RX descriptor is
consumed merely to decide whether to sleep. Permanent routes and DMA backing
remain retained after worker retirement, including late interrupts.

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


## Persistent platform owner and controlled mapping transition (ADR0022)

`runtime::Runtime::initialize(active, acpi, image, entries)` is the persistent
alternative to `irq_boot::smoke`, with exactly the same inputs and unsafe boot
preconditions. It returns `Result<(Runtime, irq_boot::Evidence), runtime::Error>`.
Choose one path, once. Both call the same production `irq_boot::prepare` code:
ACPI selection, full-map exclusion, permanent controller mapping/initialization,
and the unchanged arm/cancel/rearm smoke. Runtime retains its tested controller,
clock and timer binding (cancelled/masked on return). The standalone smoke API
and acceptance evidence are unchanged; it does not return reclaimable ownership.
The refactored irq_boot unsafe-keyword ceiling is **9** (previous 7 plus the
standalone unsafe wrapper contract/delegation).

Shared Runtime surface (no architecture dispatch needed by the Host):

- `bind(&mut self, id: u32, Trigger, Polarity) -> Result<Binding, Error>`;
  `mask/unmask(&mut self, &Binding) -> Result<(), Error>`;
  `count(&self, &Binding) -> u64`.
- `now_ns(&self) -> Result<u64, Error>`, `now_ticks(&self) -> u64`,
  `frequency_hz(&self) -> u64`, using the retained real hardware clock.
- `disable_interrupts(&self) -> InterruptState` and unsafe
  `restore_interrupts(&self, InterruptState) -> Result<(), Error>`; tokens are
  private, non-cloneable, same-CPU and consumed in LIFO order. Unsafe
  `enable_interrupts(&self) -> Result<(), Error>` requires no outstanding critical
  section/token and all source-service obligations satisfied.
- Unsafe `extend_mapping(&mut self, &mut Active, Mapping)
  -> Result<InspectionReport, Error>` preserves the original Active contract.
- Unsafe `claim_ports<O>(&self, owner: O, base: u16, bytes: usize)
  -> Result<PortRange<O>, Error>`, then `io_read(&self, &PortRange<O>, offset,
  IoWidth) -> Result<u32, Error>` and `io_write(..., value: u32)
  -> Result<(), Error>`. `IoWidth` is the actual `acpi::host::Width` enum.

Runtime, Binding ownership, and mask tokens never expose raw vector pointers or
hardware controller references. Runtime and port/mask tokens are !Send/!Sync.
The parent permanently retains Runtime, Active, image/firmware and every old/new
fault resource; Runtime need not occupy a fixed address because ISR assembly
never borrows it. The Host must serialize all foreground use on the sole boot
CPU; its Sync implementation cannot authorize concurrency or reentrancy here.
Bindings are never freed/reused by this layer. Unregistration means masking and
joining the parent's foreground callback/work state; the parent may retain that
binding for reuse rather than bind the same source twice.

The existing direct `Active::extend_mapping` limitation remains: its original
IDT/VBAR and masked-state checks have not changed. Runtime captures the original
owned fatal vector identity before preparation (whose mappings validate that
original state), and the exact installed IRQ identity after successful preparation.
The sealed mapping guard masks local interrupts, compares the known IRQ vector,
roots and controls, installs only the captured owned fatal vectors, and calls
unchanged Active verification/publication. On return or unwind it verifies the
fatal state, restores only the known IRQ vector, verifies it, then restores the
incoming local mask. No client closure executes with fatal vectors selected.
Unexpected state during restoration halts masked; an arbitrary replacement
pointer is never adopted. A returned mapping error poisons Runtime: retain all
backing and fail closed, no retry/resumption. Numeric rejection should happen
in the parent's resource admission before invoking this irreversible boundary.

This is the sole explicit exception to the prior prohibition on later descriptor
mutation, not general permission to reload descriptors. All roots and backing
remain permanent; there is still no hardware unmap operation. The original
fatal and IRQ resources must never be mutated, reclaimed, or aliased. Display
claim/drawing remain available after mappings complete and the mutable borrow
ends. SCI routing requires independently validated FADT/MADT trigger/polarity
and ownership. A binding is not a claim of working SCI or full uACPI acceptance.
ISRs remain counter/mask/EOI-only assembly: callbacks and deferred work run only
in parent-managed foreground code after observed delivery, with source service
and quiescence before re-unmasking. No ITS, MSI, SMP or scheduler is added.

New runtime unsafe-keyword ceiling: **14**. Focused pure runtime tests: **0**.

ARM guard normalizes DAIF to 1111 for the existing verifier and restores the
entire incoming DAIF value afterward. It compares the existing memory::State
controls plus SPSel, keeping actual EL1t and its permanent SP_EL1 IRQ stack.
VBAR changes use ISB. Native port claims/read/write return Unsupported; MMIO
remains a separate owned-mapping service, never fabricated port access.


### Native timer service delta

Both Runtime implementations now expose `arm_timer(&mut self, absolute_ns: u64)
-> Result<(), Error>`, `cancel_timer(&mut self) -> Result<(), Error>`, and
`timer_count(&self) -> u64`. These reuse Prepared's existing timer binding and
Clock; successful initialization leaves the actual count at **2**, not zero.
The mutators take the existing local mask guard and run the unchanged state/
poison checks before device access. Arm cancels any old compare, masks the timer
binding, programs the absolute hardware-clock-epoch deadline, then unmasks that
same binding. If unmask fails, it cancels the newly programmed compare and
returns the original controller error. Cancel disables the compare and masks
the binding. Neither method enables local interrupts or changes the caller's
incoming mask. Invalid state/poison rejects without device access. Counter
observation follows the existing count() contract and changes no hardware.
Already accepted pending interrupts cannot be retracted; callers must account
for them when interpreting delivery after cancellation/rearm.

Review delta is limited to these three methods and this contract: vector guard,
controller preparation, binding ownership, and existing methods are unchanged.
No new unsafe tokens, ISR callbacks or test-only success path. Parent verifies
post-guard rearm/delivery with mapping entered both masked and enabled, using
count 2 as the initialization baseline and real-counter bounded waits.


Host exclusion metadata: `Runtime::reserved_mmio()` and `reserved_ports()` lend
immutable `&[irq_boot::Range]` numeric intervals from Prepared's actual selection.
The two MMIO spans are precisely those retained by production mapping, including
the whole ARM GICR region. ARM ports are empty. X86 PCAT_COMPAT reserves both PIC
command/data pairs at 0x20..0x22 and 0xa0..0xa2; absent PCAT, ports are empty.
No CF8/CFC config owner currently exists here, so none is reported. Caller adds
serial/framebuffer and any separately owned configuration ports. Getters confer
no mapping/access authority, and unsafe ceilings remain unchanged. ADR0022
records the focused selection test and kernel runtime-guard acceptance format.
