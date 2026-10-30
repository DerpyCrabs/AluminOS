# ADR-0019: Paired bootstrap interrupt and timer backends

Status: implemented for independent review; hardware acceptance pending.

## Decision

Introduce the dependency-free `kernel/platform` crate plus paired architecture
interrupt/time modules. Do not wire consumers or edit workspace, kernel,
transition, fault, memory, harness or policy files in this implementation task.
Parent owns integration after review and hardware acceptance.

Shared code defines retained mapped/physical-memory tokens, typed volatile
access widths, errors, bindings, atomic delivery counters, checked time
conversion, the controller/timer traits and unsafe OrderingBackend contract.
All architecture conditions, registers, assembly and barrier implementations
live in `arch/`. Tokens are specialized through architecture aliases, keeping
owner integration explicit without importing memory policy into the crate.

The sole bootstrap CPU uses permanently installed counter-only assembly IRQ
handlers. No mutable component borrow survives interrupt entry. The boundary
preserves all interrupted machine state by touching only saved integer registers;
it never invokes compiled handlers or touches FP/SIMD/TLS state. ARM supports the
observed EL1t boot via an owned SP_EL1 exception stack as well as EL1h. Exceptions
are fatal. Wired IRQs mask before EOI for bounded foreground service; timer
rearm is independent. Future C/C++ callbacks require a new complete entry ABI;
this interface is not called production-ready uACPI support.

ARM provides GICv3 distributor/redistributor/CPU interface, physical generic
timer, owned LPI tables and ITS command/device/collection/ITT setup. The initial
ITS supports one IORT-resolved requester, collection zero, 8192 LPIs, direct
tables and independently proven coherent WB RAM. Unsupported cache attributes,
extents or hardware fail; no ordinary heap pointer is promoted to DMA proof.
x86 provides xAPIC, IOAPIC wired routing, physical-destination MSI messages and
CPUID.15-derived genuine TSC-deadline. MSI-X source masking remains in transport.
Neither backend has a countdown fallback, fake MSI completion or daemon.

Owners enter ManuallyDrop before controller initialization. Partial publication,
errors and unwinding retain all buffers; there is no teardown until a reviewed
quiescence protocol exists. This intentional permanent bootstrap retention is
bounded and explicit. Constructor ownership/provenance obligations remain unsafe
because parent-owned resource validation lives outside these new files.

See [ARM contracts and sources](../arch/aarch64/INTERRUPTS.md) and
[x86 contracts and sources](../arch/x86_64/INTERRUPTS.md) for exact resources,
API sequence, encodings, limitations and pending hardware gates.

## Verification scope

Only isolated Spark2/3 source, freestanding compilation/link, focused host
predicates and linked assembly inspection are authorized here. No local
build/test, QEMU run, subagent, commit, existing-file edit or policy exemption.
Parent owns guest acceptance for timer arm/cancel/rearm, wired mask/EOI and
MSI-X/LPI paths on both targets before any full uACPI consumer.

Evidence is recorded below after final focused verification.

Final focused evidence (2026-10-26): isolated
`spark-3:/home/crab/Projects/AluminOS-runs/irq.RxuJsdyD`.
`probe.rs` compiles the actual architecture modules and shared crate directly,
without workspace edits. `linked.rs` is a **never executed** freestanding
monomorphization fixture calling controller, timer and ITS APIs, so generic
paths and assembly references must compile/link on both targets. It is not a
boot image and its synthetic addresses are never used by hardware.

- `aarch64-unknown-none` and `x86_64-unknown-none`: final optimized freestanding
  library compilation and executable linking passed.
- `green.log`: eight focused host tests passed (time conversion, deadline
  rounding, ITS command fields/rejections, MSI/IOAPIC encoding, CPUID.15
  validation, assembly boundary, shared architecture separation, EL1t stack).
- `red.log`: deliberate floor-rounding mutation failed both time predicates;
  six unrelated predicates still passed. No defective source was copied back.
- `*/linked.asm`: disassembled actual linked entries. Checked all 16 ARM vector
  slots, 2 KiB VBAR alignment, slots 1/5 IRQ selection, stackless bank switch,
  ERET/IRETQ and absence of compiler calls/FP/TLS instructions in IRQ bodies.
- Final link SHA-256: ARM
  `cfbb2516f4d1985d68506cb05bb8e86838ae6e5baf67291ce3ad92f0867350f1`;
  x86 `1188b28bbaaf6704e7eaf7f0e53fca1aa5e108896a3cb4135b8eaf92389eea69`.

These establish source/link properties only. Remaining gates are parent-owned
mapping/DMA proof integration, independent review, actual EL1t timer/wired IRQ
execution and both-target device MSI-X/LPI delivery. No hardware acceptance or
production uACPI readiness is claimed.

## B1 review correction: architecture-owned ITS extent policy

The source audit's B1 is addressed without changing either `INTERRUPTS.md`.
`TableMemory::new` now uses shared `table_extent_is_valid`: nonempty length,
checked VA end and checked physical end only. ARM's
`its_table_extent_is_valid` owns the 64 KiB VA/PA alignment, allocation-length
multiple and end-at-or-below-2^48 requirements. `Its::initialize` checks all six
retained buffers before the first hardware read, buffer zero or publication;
its existing early ManuallyDrop retention is unchanged. A numeric VA accessor
allows validation without exposing a slice. With generic byte-aligned buffers
now admissible, write64 checks the actual final pointer alignment and checked
access bounds rather than relying on constructor-implied base alignment.

Focused evidence only, isolated
`spark-3:/home/crab/Projects/AluminOS-runs/irq-b1.ZT987rCh`:

- `red.log`: three `table_policy` tests; generic extents failed under the old
  shared policy (1-byte extent rejected), ARM rejection and publication-order
  checks passed. This was a behavioral failure, not a missing-API compile error.
- `green.log`: all three passed after moving the policy; eight unrelated tests
  were filtered out. Cases cover sub-64KiB/unaligned/above-48-bit generic
  extents, empty and overflowing ranges, ARM alignment/size/address rejection,
  exact 2^48 end acceptance, and all six buffers before publication.
- `unsafe-inventory.log`: existing policy `code_only` masking function only;
  no policy checker or policy modification. Exact inventories/ceilings remain
  platform 20 (proposed; auditor previously withheld approval pending B1), ARM
  interrupt 31, ARM time 6, x86 interrupt 32, x86 time 6, tests 0. No new unsafe
  sites; architecture ceilings retain the source audit's approval scope.
- `sources.sha256`: platform
  `b8381d1a697d2f9778b096b48e032745d7f4cc08a6a0226fcced268625832985`,
  ARM interrupt `5842a82b5020ef491049f8fd01035c1b965ff0f4b5f7f732a56187100f7c9fe4`,
  tests `daff77b6e2ea4ddd79cf473670d2014106e170b2cf2fce5a075ee5fe50a1378c`.

This correction did not run guests, local builds/tests, or new freestanding
links; the earlier link evidence above describes the pre-B1 source revision.
Only shared platform, ARM interrupt, focused tests and this ADR changed.

## Finite runtime acceptance

Both actual timer/controller-initialization paths now pass arm/cancel/rearm
checks followed by unchanged framebuffer panels. See
[timer runtime evidence](../audits/2026-10-26-timer-runtime.md) and
[independent acceptance](../audits/2026-10-26-timer-acceptance.md).
The first x86 run correctly failed due to absent invariant-TSC advertisement;
QEMU patch0003 corrected that opt-in capability without relaxing kernel checks.
SCI, device MSI-X/LPI delivery, production callbacks and general scheduling
remain outside this acceptance. Architecture-specific host test wiring now
lives in `arch/*/interrupt_host.rs`; no checker exemption was added.

## Goal1c terminal x86 per-CPU delivery (2026-10-30)

The focused q35 `smp` image now uses distinct local LAPIC/deadline and private
GDT/TSS/IST resources for four admitted CPUs. It is a terminal bring-up owner
handoff after the existing primary timer/runtime tests, not a second live owner
of those controllers and not yet the production per-CPU Runtime integration.
Each CPU independently validates invariant-TSC, deadline support and CPUID.15
frequency. CPU0 sends real physical-destination IPIs to every admitted CPU,
including itself. Counter-only assembly records actual delivery and actual IRQ SP;
all observed SPs must lie in the destination's private IST4. Normal service IRQs
remain masked, APs allocate/dispatch nothing, and all stacks/roots stay retained.

`run.PlQIX8Ul` passes this four-CPU gate under the separately pinned, explicitly
single-thread TCG deadline candidate; all16 existing one-CPU default images and
the full host suite pass in `run.HyMWEoWu` with their original pins. The separate
browser regression is tracked in the x86 acceptance index. Kernel x2APIC
selection is conditional on CPUID, but the pinned TCG exposes xAPIC only. No
x2APIC execution, x86 KVM concurrency or performance acceptance is implied.
See ADR0115's handoff contract and
[the retained evidence index](../tests/runtime-performance/smp/x86/README.md).


## Goal1c retained native IRQ ownership

The native Host path retains CPU0's original Runtime, IRQ IDT, device bindings
and timer. APs own their own LAPIC/deadline/IDT/GDT/TSS/IST resources; fixed GS
records authenticate local IRQ tokens while FS remains task TLS (ADR0059).
Both primary and secondary paths select x2APIC MSRs when CPUID offers them,
otherwise the retained UC xAPIC mapping. Direct IOAPIC/MSI destinations must
fit eight physical APIC-ID bits; truncation is rejected. Full APIC IDs remain
available for IPIs. The TCG closure verifies xAPIC only.

The neutral service API consumes authentic PCI/DMA source and live destination
receipts. x86 reserves genuine MSI-X vectors160–223 before source enable and
installs finite destination-local counter/EOI stubs. ARM retains its real ITS
ownership backend. Four-CPU Browser IRQ/HTTPS and all-AP pthread/panic proof pass
in `run.SAUljzXS`; ARM/KVM service delivery/panic regression passes in
`run.tXyt2yml`. IPI TLB retirement uses separate private NMI IST1 and the bounded
BBM/ACK protocol in ADR0116. No ISR calls Rust, allocates, schedules or enters
foreign code. No x2APIC runtime, x86 KVM concurrency or performance claim follows.
