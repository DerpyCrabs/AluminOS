# Primary LAPIC, IOAPIC and TSC deadline

Implementation for independent review and parent-owned guest acceptance. IRQs
have fixed atomic counter handlers; this is not a completed uACPI callback API.

## Integration

Parent adds `pub mod interrupt; pub mod time;` and `aluminos-platform` dependency.
`interrupt::MmioRegion<Owner>` is the shared retained token specialized to this
architecture's ordering backend. Supply exclusively owned ACPI-discovered UC
LAPIC and IOAPIC mappings, each at least 4 KiB. No arbitrary PA probe or kernel
QEMU detection occurs. The architectural MSI address encoding is not an MMIO
mapping authorization.

`unsafe Controller::initialize(lapic, ioapic, madt_gsi_base)` requires the sole
CPL0 bootstrap CPU with IF=0, current permanent owned fatal IDT/GDT/TSS, and
stable code/storage/stack mappings. Parent must already mask the legacy PIC,
resolve any ACPI routing overrides, and establish direct APIC message routing
without interrupt remapping. CPL0 is retained throughout bootstrap. CPUID selects x2APIC
MSRs where offered, otherwise xAPIC UC MMIO; IOAPIC/direct MSI destinations
remain restricted to eight-bit physical APIC IDs and reject truncation. Native
SMP admission below is the sole supported later descriptor handoff. Existing memory/fault verification expecting IF=0 and
its original IDT must finish before this explicit IRQ-phase handoff.

The backend validates the enabled LAPIC and APIC-base MSR against the supplied PA,
masks controller sources, copies all exception gates 0..31 unchanged (including
IST fault paths), and installs IRQ gates 32..255 into permanent image storage.
Vector 41 retains the synchronous Win64 INT 29h trap. Vectors 3, 31 and
41 allow software calls from trusted CPL1 Win64 code. Vector 31 is reserved
for the Win64 ABI stub in kernel text. Its short entry uses the current
CPU's RSP0 stack with interrupts masked. The scheduler tail runs at CPL0
and restores the interrupted selectors with the complete original frame.
The Win64 code and data descriptors follow the TSS in the GDT.
GSI pins (max 120) use vectors 32..40 and 42..152, MSI vectors 160..223; timer vector 240;
spurious vector 255. The relative-offset stub table also links in PIE fixtures.

`bind(gsi, trigger, polarity)` installs a masked IOAPIC route. Use MADT overrides
and FADT SCI semantics, not ISA edge/high defaults for SCI. `mask/unmask` operate
on that binding. The assembly handler masks the wired pin before EOI, so a held
level cannot starve foreground service; clear/service it before unmasking.
Every IOREGSEL/IOWIN pair is protected by an IF-preserving local guard, as are
whole bind/mask/unmask operations. The ISR touches no Rust controller reference.

`allocate_msi()` reserves a vector and returns `(Binding,MsiMessage)`, physical
APIC destination, fixed edge delivery. **MSI-X masking belongs to the PCI source
transport**; controller mask/unmask on MSI bindings returns Unsupported, because
xAPIC has no per-MSI-vector mask. Keep the device MSI-X entry masked until ready.
No fake mask or no-op successful route is returned.

Call `bind_timer()`, then `unsafe DeadlineTimer::initialize()`, unmask its binding
and `unsafe enable_local()` when ready. Initialization requires architectural
TSC, TSC-deadline, invariant TSC and complete CPUID.15 denominator/numerator/
crystal data; unsupported or fractional-Hz cases fail. It never substitutes
countdown/HPET/calibration/model-name frequencies. The LVT mode is genuine
TSC-deadline and IA32_TSC_DEADLINE supplies arm/cancel. MFENCE orders xAPIC MMIO
before WRMSR. LFENCE/RDTSC/LFENCE observes time. Epoch/frequency must remain stable
without wrap/migration/external TSC writes. Nanosecond conversion is checked and
rounds deadlines upward; deadline zero maps to tick 1 rather than cancel. Cancel
does not retract a previously accepted interrupt.

## State and resource lifetime

All controller tokens enter ManuallyDrop before initialization; failure/unwind
cannot release live MMIO backing. Installation is one-shot, resources remain
pinned permanently, and partially initialized state requires reboot.

IRQ stubs push the vector; the common entry saves only RAX/RCX/RDX, which are
all registers it uses, increments a fixed atomic counter, masks wired sources,
and writes EOI. It never calls Rust/C or touches FP/x87/SIMD/extended state,
FS/GS/TLS, selectors, CR registers, or the interrupted general registers it does
not save. IRETQ restores hardware-saved RFLAGS/PC/stack. The kernel must use the
freestanding no-red-zone target. Spurious vector 255 returns without EOI. Fault
vectors remain fatal. Adding a compiler-generated handler call would invalidate
this preservation proof and requires a separately reviewed complete entry ABI.

## Primary references and gates

[Intel SDM](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf),
Vol. 3A chapter 12 (APIC, MSI message format and TSC-deadline §12.5.4.1), Vol. 2
(CPUID, RDTSC, IRET), Vol. 3A interrupt/exception entry are the architectural
contracts. [Intel 82093AA IOAPIC specification](https://www.intel.com/content/dam/www/public/us/en/documents/datasheets/82093aa-io-apic-datasheet.pdf)
defines selector/window access and redirection bits. Register widths are u32
volatile MMIO; MSRs use RDMSR/WRMSR, not ordinary memory reads/writes.

Parent owns real timer arm/cancel/rearm, mask/EOI, MSI-X and SCI guest tests plus
FP/TLS continuity checks. Linked fixtures and host predicates do not establish
those results. No QEMU execution is performed by this implementation task.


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

X86-specific admission requires CPL0/IF=0, no red zone, permanent owned fatal
exception IDT/GDT/TSS/IST and stable code/stack. MADT must identify the enabled
bootstrap xAPIC ID and a unique IOAPIC; honor its local-address override and GSI
base. Only MADT PCAT_COMPAT authorizes exclusive mask writes to PIC ports 0x21
and 0xa1; without that flag no PIC ports are touched and the platform must have
no active legacy PIC. The controller preserves exception gates, but their
original resources must remain owned forever. CPUID.15/invariant TSC/deadline
support must be truthful with no migration or TSC writes; acceptance uses the
pinned patched QEMU declared by ADR0015, without kernel QEMU detection or guessed
frequency. No MSI/interrupt-remapping domain is established by this smoke.

Diagnostic errors preserve the backend cause as `Controller(platform::Error)`,
`Timer(platform::Error)`, `Binding(platform::Error)`, `Mmio(platform::Error)`,
`Madt(acpi::Error)`, `Gtdt(acpi::Error)`, or `Mapping(&'static str)`. The parent may print `Debug` on failure outside the
TIMER acceptance-marker namespace. No ISR logging or callback is introduced.

X86 mapping state failures additionally retain `MappingState(transition::Error)`.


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

New runtime unsafe-keyword ceiling: **16**. Focused pure runtime tests: **0**.

X86 guard preserves IF only (it does not reload unrelated RFLAGS bits), and
captures exact IDTR/GDTR, segments/TR, CR0/CR3/CR4, EFER/PAT. Existing Active
verification additionally rechecks MTRRs and its original owned fault resources
before/after publication. No GDT/TSS/IST mutation occurs. Port access uses one
IN/OUT of exactly U8/U16/U32, checking offset+width and the complete claimed
extent against 65536 without wraparound. Owner authenticates access widths,
side effects and exclusivity, including exclusion of existing PIC/serial/PCI
configuration claims. Compiler ordering stays inside the architecture boundary;
there is no caller-visible raw asm or port-number-only safe constructor.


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

## Focused SMP handoff (Goal1c)

The sole-primary Controller contract above still governs ordinary images.
`test-smp` may terminally transfer local LAPIC/deadline programming to the
architecture SMP owner after the existing bootstrap tests, before Host or
foreign admission. Limine MP descriptors must match the enabled MADT UID/APIC
set exactly. Each admitted CPU installs private GDT/TSS/exception/IRQ stacks,
uses GS for its immutable home record and preserves FS for task TLS. CPUID
selects x2APIC when offered, otherwise xAPIC; the pinned four-CPU TCG profile
currently verifies xAPIC only. Timer240, wake IPI241 and spurious255 have finite
assembly handlers, with IRQs on private IST4. No Rust or allocator runs there.

The shared mapping owner uses LAPIC NMI-delivery IPIs on private IST1 to make
progress while a peer waits for the mapping lock with IF=0. These require the
closed board's exclusive NMI-use contract, forbid PGE/PCIDE, and ACK only after
a complete CR3 reload. See ADR0116 for BBM ordering, failure retention and actual
fault/negative-control gates. A maskable shootdown vector alone would deadlock.

Focused schedulers use the shared Homes and WaitDomain contracts with local
CPU-tagged LIFO IRQ tokens. Idle masks through epoch check and TSC-deadline
programming, then executes `STI; HLT; CLI`; the STI shadow closes the pending-IPI
window. Both hardware IF restoration and rejected foreign/stale/order tokens
are exercised on all four CPUs. The million-wake gate is green. These terminal
profiles do not yet retain the original device Runtime for a multi-CPU browser;
production Host/personality/executor admission remains separate stage4 work.
No simultaneous x86 execution or KVM concurrency is established by TCG.


## Native four-CPU handoff (Goal1c)

`arch/x86_64/smp_host.rs` retains CPU0's actual Runtime, timer binding and IRQ
IDT, installs its private GS/NMI/wake slots with local IRQs masked, and gives
each AP its own GDT/TSS/exception IDT, ISTs and TSC-deadline timer. All IRQ gates
use the corresponding private IST4. FS belongs to ABI task TLS; GS remains the
fixed CPU record throughout CPL0 execution, without SWAPGS. Native idle holds
the same-CPU LIFO IRQ token across epoch/IRQ observation checks and deadline
programming, then executes `STI; HLT; CLI`.

Native device routing consumes an authenticated still-masked PCI/DMA source and
a CPU0-issued live destination receipt. CPU0 reserves a genuine MSI binding,
installs the destination's finite counter-only handler before source unmasking,
and returns its actual MSI address/data. Vectors160–223 increment both the
retained binding counter and a GS-relative destination counter before local
EOI. There is no fabricated GIC redistributor/ITS on x86. ARM's neutral service
adapter retains its original ITS ownership path.

xAPIC delivery is verified under the pinned single-thread TCG closure. The
x2APIC branch has host admission tests but no runtime hardware acceptance.
ADR0116 defines the separate NMI-delivery-mode IPI TLB retirement protocol,
its bounded ACK/fatal timeout, TCG limitations and required future x86 KVM run.
