# ADR0022 · Persistent platform runtime and owned vector transition

Status: accepted for the finite persistent timer/controller and masked/enabled
mapping-guard tranche on both targets; broader concurrency remains unimplemented.

## Context

Full uACPI Host needs retained controller bindings, a real monotonic clock,
exclusive native port access and later owned mappings. The accepted timer smoke
already discovers/claims controllers and validates delivery, but returns evidence
only. Active intentionally accepts extensions only under its original owned
fatal vectors and masked bootstrap controls. Relaxing that verifier to accept an
arbitrary current vector pointer would discard the fault-resource proof.

## Decision

Factor the production irq_boot entry into a crate-private preparation result
containing the tested Controller, Clock and timer binding. The existing smoke
wrapper delegates to it unchanged. Runtime::initialize delegates to that same
path and returns (Runtime, Evidence), with no second bootstrap implementation.
Initialization remains one-shot; the parent chooses the standalone smoke or the
persistent path, not both. Its unsafe contract permanently retains the same
Active/image/ACPI and old/new vector/stack/GDT/TSS/IST resources. Runtime is
movable but !Send/!Sync; ISR assembly never stores a reference to it.

The architecture-local guard captures fatal vector identity before preparation
and exact IRQ identity after it. Successful production preparation establishes
that the original state matched Active. Later extension masks local interrupts,
checks exact owned IRQ state/roots/controls, temporarily installs the original
owned fatal vectors, invokes Active::extend_mapping without changing its checks,
then restores the known IRQ vectors and incoming mask. A private Drop guard
covers return/unwind; no foreign closure runs in the transition. Unexpected
restoration controls halt masked rather than adopt unknown descriptors. Every
returned mapping failure poisons Runtime and requires permanent retention and
fail-closed boot; Host admission must reject unsupported resources beforehand.
This narrowly owned transition is the only permitted descriptor-mutation
exception. Direct Active calls still reject IRQ state. No unmapping is provided.

ARM compares memory::State plus SPSel, uses ISB for VBAR, masks all DAIF during
the original verifier and restores the saved DAIF. X86 compares IDTR/GDTR,
segments/TR, CR0/3/4, EFER/PAT, preserves IF, and relies on unchanged Active for
its additional MTRR/owned-fault checks. Original resources remain permanently
owned even while their vector pointer is temporarily inactive.

Bindings are private non-cloneable wrappers; bind/mask/unmask are serialized
foreground operations and count is the real atomic delivery counter. The clock
uses the already validated CNTFRQ/CNTPCT or CPUID.15/invariant TSC; no host timing,
calibration fallback or guessed frequency. Native port tokens retain a caller
supplied owner under an explicit unsafe exclusive-resource contract. X86 checks
all offsets/widths against the exact nonwrapping 16-bit port extent and uses
native-width IN/OUT; ARM returns Unsupported. Host's existing Width type is
reused. There are no ISR callbacks, fake SCI handlers or port-success stubs.

## Limits and verification

Parent owns synchronization for its Sync Host, resource admission, foreground
callback dispatch, SCI routing proof, source deassertion, unregister/join and
work completion. This is not an SMP, scheduler, ITS/MSI or complete AML acceptance
claim. No callback may execute from ISR assembly or during the mapping guard.
A still-pending hardware interrupt may arrive after mask restoration; its
counter-only handler must remain valid independently of foreground borrows.

Focused host tests exercise real production numeric range/vector predicates;
both target link fixtures retain Runtime initialization, post-handoff extension,
mask-token restoration, bindings and native I/O implementations without forging
port claims. All checks run only on Spark3. No guest was run by this implementation.
Parent guest acceptance must cover enabled and masked entry, unchanged roots,
real post-handoff RAM/MMIO readback, restored IRQ delivery, mask preservation,
and display acceptance after transition. These remain gates, not inferred from
successful compilation or the earlier standalone timer guests.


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


## Post-handoff runtime guard acceptance smoke

`kernel::runtime_smoke::run(frames, active, runtime)` is an unsafe, one-shot
bootstrap probe returning `Result<Evidence, Error>`. It requires the fully masked
post-initialize state, count 2, no outstanding mask tokens/critical sections,
no other unmasked sources, matching permanent Frames/Active/Runtime owners,
and exclusive unused VAs 0x40002000/0x40003000. Parent calls it after printing
TIMER evidence and before display borrowing. No architecture cfg or assembly
appears in the probe; it uses the native Runtime APIs only.

Two genuine 4 KiB Pages leases enter ManuallyDrop immediately on allocation,
before any later fallible operation. Success, error and unwind retain them
permanently. The first mapping is entered masked; volatile alias writes/readback
at both page ends are checked against the genuine HHDM page. Roots must remain
unchanged. A fresh 10 ms timer deadline then expires during a >=20 ms real-counter
observation while count remains 2. Only after consuming the initial mask token
and explicitly enabling interrupts may count reach 3. The second mapping is
entered enabled, verifies the second page and preservation of the first alias,
and requires unchanged roots. A timer armed AFTER that transition must reach 4
without another enable call, proving incoming enabled state was restored. A final
quiet interval rejects duplicate deliveries. All waits have counter deadlines
and 20,000,000-iteration ceilings; there is no IRQ-dependent HLT/WFI wait.
Cleanup masks local interrupts on every return/unwind and cancels/masks the timer
when Runtime remains usable. A poisoned owner may reject cancellation, but local
interrupts stay masked; all errors require fail-closed boot, never retry/reclaim.

The frozen serial format, printed only from successful Evidence, is:

```
AluminOS: RUNTIME frequency=<frequency_hz> baseline=2 masked=2 first=3 second=4 masked-ticks=<masked_elapsed_ticks> aliases=2 roots=unchanged
```

Evidence fields: `frequency_hz`, `baseline_count`, `masked_count`, `first_count`,
`second_count`, `masked_elapsed_ticks`, `alias_pages` (u64), and `roots: [u64; 2]`.
Parent additionally compares the returned roots to Active before printing the
constant `roots=unchanged`. `scripts/test-runtime.py` requires one exact mapping,
initial timer, runtime and TEST PASS marker in that order, consistent positive
u64 frequency/counter evidence, and >=20 ms masked pending observation. It rejects
the retained old accepted ARM timer guest log and passes focused synthetic parser
positive/negative cases; synthetic positives are not guest acceptance.

A Spark3 private fixture copies the current parent main into a separate source
file, adds the probe call and serial print, and redirects only that private
Cargo binary path. Existing main.rs is not edited. Both real targets compile/link
with full ACPI source (including host::Width); actual guests remain parent-owned.
Probe unsafe-keyword ceiling: **3** (entry contract, runtime operations, alias I/O).

## Authentic Host exclusion metadata

Prepared retains the exact two mapped controller intervals selected by production
initialization. Runtime lends them via `reserved_mmio() -> &[irq_boot::Range]`;
`reserved_ports() -> &[irq_boot::Range]` has the same shape on both architectures.
Range fields are public `start` and `len` u64 values. These immutable numeric
views confer no resource access/mapping authority and cannot construct an owner.
ARM includes the full mapped GICR region, not just the selected frame pair, and
returns no ports. X86 includes the MADT local-address override and selected
IOAPIC aperture. Under MADT PCAT_COMPAT it reserves both architecture-defined
PIC command/data pairs (0x20..0x22 and 0xa0..0xa2), preventing another owner from
reprogramming the PICs whose masking it holds. Without PCAT_COMPAT no PIC ports
are reported. Current preparation owns no CF8/CFC configuration mechanism and
reports no invented PCI-config reservation. A future config-port owner must add
its own exclusion. Serial and framebuffer exclusions remain the Host caller's
responsibility. No aperture, MMIO access, probing, or new unsafe site is added.

Scoped acceptance: [native ACPI review](../audits/2026-10-26-native-acpi-acceptance.md).
Earlier pending statements describe the recorded implementation stages; the audit
and runtime record delimit the accepted final scope.
