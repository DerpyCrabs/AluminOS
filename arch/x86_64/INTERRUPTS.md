# Bootstrap xAPIC, IOAPIC and TSC deadline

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
without interrupt remapping. No EL0/ring3, SMP, x2APIC or later descriptor
mutation is supported. Existing memory/fault verification expecting IF=0 and
its original IDT must finish before this explicit IRQ-phase handoff.

The backend validates enabled xAPIC and APIC-base MSR against the supplied PA,
masks controller sources, copies all exception gates 0..31 unchanged (including
IST fault paths), and installs IRQ gates 32..255 into permanent image storage.
GSI pins (max 120) use vectors 32..151; MSI vectors 160..223; timer vector 240;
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
