# Finite ARM memory acceptance probes

Implementation for review, not accepted hardware evidence. Contract:
[`negative-memory-design.md`](../../audits/2026-10-26-negative-memory-design.md),
including its final coordination predicates. Baseline is `e17f7cd`.

`memory_probe.rs` is enabled only by the parent's `test-memory` module wiring.
Both entry points reject a case different from the immutable build selection.
`reject_before_activation(PreCase, BootManifest, Image, SerialPort)` is unsafe
and returns `Result<RejectionEvidence, ProbeError>`.
`run_after_activation(&mut Active, PostCase)` is safe and returns
`Result<FaultEvidence, ProbeError>`. Evidence constructors/fields are private;
`.record()` returns only the frozen common scalar record. Neither entry accepts
an address, recovery closure, table owner, or arbitrary exception handler.

## Authority and rejection

`memory::prepare` is extracted from production takeover without removing any
input gate. It validates controls, retained high image/stack, transition symbols,
arena separation, and UART. In test images it also checks the fixed probe code,
RO target and RW/NX target pages against the production manifest. Production
build/verify and switch remain in `takeover`.

Pre cases acquire the genuine unused arena under the same caller obligations
as takeover, call the parent's `probe_store::reject` adapter, and compare actual
TTBR0/TTBR1 and all captured controls afterward. No activation call is reachable;
zero activation calls is a structural property, not a simulated successful
switch. Capacity uses `required_pages` then a needed-minus-one capacity, with
zero writes. Malformed verification writes raw descriptor 2 into root0/slot0
only after genuine construction. The shared adapter requires exact production
Capacity/Descriptor errors and injection count one and never returns its owner.
The acquisition token remains consumed even on failure.

## Fixed fault boundary

`Active` permits one attempt and validates production controls plus a complete
walk rooted in freshly read TTBR0/TTBR1 before and after the assembly call.
No tables or roots are edited. The only changed exception resource is temporary
VBAR plus architecturally clobbered exception registers; DAIF stays 0x3c0.

The assembly call saves x19–x30 on a 128-byte aligned stack frame and saves
ELR_EL1, SPSR_EL1, FAR_EL1 and ESR_EL1. No Rust, allocator, scheduler, SIMD,
IRQ handler or general dispatch runs while temporary VBAR is installed. x0 is
an internally selected finite index; x1 points only to the caller's exclusive
72-byte stack output. Targets, expected PCs, VBAR and recovery are linked symbols
or the fixed retired alias. The private FFI is not a public pointer capability.

Only vector offsets 0 (current EL, SP0, synchronous) and 0x200 (current EL,
SPx, synchronous) can recover. All other 14 slots stop. Each entry writes its
actual slot into x14; the handler compares it with the incoming SPSel-derived
slot. It requires exact ELR, FAR, masked ESR, SPSR low ten bits matching entry
mode (0x3c4 for EL1t or 0x3c5 for EL1h, masks set), and count zero before
recording its single fault. Exception entry selects SP_EL1, but neither vector
nor handler accesses SP or calls Rust. ERET restores the caller's original bank;
cleanup and callee-save restoration then use the original live stack. It returns via ERET to one fixed assembly cleanup address. A wrong
frame or another fault stops without evidence; timeout is always a harness
failure, never acceptance. A nonfaulting load/store or RET from the data sentinel
reaches cleanup with count zero and returns NoFault.

- Write text/rodata: `STR WZR`, EC 0x25, IL=1, WnR=1, level-3 permission
  fault; expected ESR `0x9600004f`.
- Execute data: `BLR` to a fixed RW/NX word containing RET; expected ELR and FAR
  equal that word's address, EC 0x21, IL=1, level-3 permission fault;
  expected ESR `0x8600000f`, full 64-bit mask.
- Retired alias: `LDR W9` from `0x20000000`, expected ESR `0x96000006`.
  Production transition actually used and retired this alias. The final UART
  mapping at `0x10000000` shares its level-0/1 path, but the alias's level-2
  entry is absent, so the exact fault level is 2.

Data-abort mask is `0xfffffffffe0007ff`: EC/IL, high extension bits and ISS
low eleven bits are checked; optional instruction syndrome bits 24:11 are
ignored. Instruction-abort mask is `0xffffffffffffffff`. Assembly uses the same
case distinction as the safe predicate and emitted record.

Cleanup reinstalls original VBAR followed by ISB, verifies it and unchanged
DAIF, restores ELR/SPSR/FAR/ESR with exact readback, and restores callee-saved
registers/SP. Only then can the Rust facade validate raw evidence and actual
roots and construct `FaultEvidence`. Unrelated faults cannot resume Rust.

## Review ceiling and evidence

Exact lexical unsafe ceilings (excluding comments/strings):

- `memory_probe.rs`: **4** — private extern block, fixed assembly call block,
  pre-rejection function declaration, genuine store acquisition block.
- `memory.rs`: **5**, unchanged — capture block, takeover declaration, two
  store acquisition blocks and transition call block.
- `host_tests.rs`: **0**.

All builds/tests ran only in isolated
`spark-3:/home/crab/Projects/AluminOS-runs/run.KIejnZII`. No local builds/tests,
QEMU, spark-1 access, child agents, commits, policy or generic-memory edits.

The fault predicate and assembly-guard tests were each observed red first.
The subsequent platform snapshot passed 26 tests. Source mutation checks remove
count/ELR/FAR/ESR/SPSR guards, fixed recovery, VBAR restoration, alias target and
stack preservation; each mutation rejects. The final execute mask correction
adds full-bit execute mutations and an assembly mask-selection mutation, checked
with the focused `arm::finite_` filter only.

Real `test-memory-write-text` and `test-memory-capacity` release images compiled
and linked. Final `test-memory-execute-data` uses the corrected case mask.
`compile-*.log`, `final-predicates.log`, `kernel-write-text.disasm` and
`kernel-execute-data.disasm` remain in that remote tree. Write-text LOAD/section
layout passed `test-kernel-layout.py`. Final linked disassembly must remain part
of the independent review; source mutation tests alone do not prove execution.
Parent owns the full immutable-image matrix and first guest execution after
independent assembly review. No negative guest is accepted by these checks.

## Architectural sources verified

Arm's [ESR_EL1 register specification](https://support.arm.com/documentation/111107/2026-09/AArch64-Registers/ESR-EL1--Exception-Syndrome-Register--EL1-)
defines same-EL abort classes, IL, WnR, FnV, S1PTW and the level-specific
permission/translation fault codes. The chosen masks additionally fail closed
on unsupported extension bits under production's existing control gates.

Arm's [AArch64 Exception Model, version 1.3](https://documentation-service.arm.com/static/67ac57fb091bfc3e0a9479cc)
explains vector offsets, ELR/SPSR capture, FAR for address faults and ERET's
restoration of PC/PSTATE. The temporary table uses the architectural 2 KiB
alignment and 128-byte slot spacing. These sources justify the architectural
mechanism; exact linked symbols, retired-alias level and restoration evidence
remain implementation-specific obligations.

Final execute-data ELF SHA-256:
`5d17a4a946dda2cbe23349f912a8e12dcbac4436a167c2197da5b81569c52e2f`.
Its linked instructions show x28 initialized to the data-abort mask, replaced
with all ones in execute setup, and used by the exception handler's ESR AND.
The final focused predicate/mutation run passed 2/2; compile/link passed.


## First guest blocker: EL1t entry (2026-10-26)

The first matrix's write-text guest returned Restore before injecting a fault.
Six restoration-stage readbacks in a single-case diagnostic derivative were all
zero, identifying an early assembly return. A second focused derivative recorded
`[0xb, 1, 0]`: stage 11 expected SPSel=1 but observed SPSel=0. Exact evidence:
`spark-3:/home/crab/Projects/AluminOS-runs/arm-restore-diag-stage2/target/xtask/logs/run-1793017103071565990-1956510/aarch64-write-text-1793017105289443068-1956510/serial.log`.
This was an unsupported incoming EL1t mode, not an exception-register writable-bit
mismatch. No restoration comparison was weakened.

The minimal fix accepts both current-EL synchronous slots, ties the actual slot
and saved SPSR to incoming SPSel, and keeps the handler stackless. There is no
banked-stack switching or SP_EL1 access. Parent approved the contract amendment
and owns matching host-parser changes (vector 0 or 512). Safe scalar diagnostic
accessor `restoration_diagnostic()` exposes `[stage, expected, actual]` only;
extra Raw output fields carry the comparison readbacks. Unsafe ceiling stays 4.

Focused updated predicates and assembly mutations failed 2/2 before the fix and
passed 2/2 afterward on spark-3 (`run.KIejnZII/sp0-red.log`, `sp0-green.log`).
No full matrix or unrelated host suite was repeated by this agent.
Arm's [Exception Model, section 5.6](https://developer.arm.com/-/media/Arm%20Developer%20Community/PDF/Learn%20the%20Architecture/Exception%20model.pdf?revision=a62f2bf2-b08a-4a4f-8cbe-38c67ddf4434)
confirms that ordinary execution may use SP_EL0 and exception entry initially
selects SP_ELx. That makes a stackless handler essential here, rather than a
reason to reject the valid incoming EL1t boot state.
