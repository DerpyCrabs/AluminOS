# Focused negative-memory source review — 2026-10-26

Verdict: architecture/common source is conditionally ready for first guests,
but the full sixteen-image matrix is blocked by one host-parser integration
defect below. Exact unsafe ceilings listed below are approved for this finite
design. This is not negative-guest acceptance, full-goal acceptance, filesystem
review, or ledger acceptance.

Reviewed against the frozen `2026-10-26-negative-memory-design.md` and parent
baseline `e17f7cd`. The parent's accepted positive matrix/runtime audit was
taken as baseline, not rerun. Read both architecture probe implementations and
MEMORY-PROBES reports, memory/fault-resource changes, common vocabulary/store
helper, main dispatch/build selection, required_pages, and xtask parser and
integration. No builds, tests, guests, additional agents, or spark-1 access.
Only this report was written.

## Blocker: ARM execute-data host mask is stale

`xtask/src/memory_probe.rs:296` unconditionally assigns ARM's data-abort mask
`0xfffffffffe0007ff`, and line 310 requires the emitted mask to equal it.
The final ARM guest correctly emits `0xffffffffffffffff` for execute-data,
as required by the frozen contract. Consequently an otherwise valid real
execute-data transcript is deterministically rejected. Conversely the host
currently accepts a weaker execute mask and ignores instruction-abort status
bits that the final contract requires it to check.

Before the aggregate matrix, select the full mask for ARM ExecuteData only;
retain the current data-abort mask for writes and retired-alias. Correct the
independent execute fixture in `fixture_status` and the corresponding table/
description in `xtask/PROBE-VERIFICATION.md`. Keep a focused assertion that the
old execute mask and unexpected execute status bits reject. This is a concrete
contract correction, not a request to repeat already-passing architecture
tests or expand the guest matrix. No implementation was changed by this review.

## Safety and evidence findings

- Pre rejection uses genuine production preparation and the inactive arena.
  `required_pages` invokes production intention/topology/physical preflight
  without writes. Capacity is reduced to needed-minus-one, and the helper
  requires exact Capacity with zero wrapped writes. Malformed mode arms only
  after successful build, writes raw 2 to real root0/slot0 on verification,
  reads through the genuine store, requires one injection and exact Descriptor.
  Both decoders reject raw 2. The wrapper and any unexpectedly verified owner
  remain inside `reject`; neither can reach activation or escape to the caller.
  Captured controls/roots must remain unchanged. No false-positive conversion
  of setup, storage, wrong-error or unexpected-success failures was found.
- ARM's assembly preserves x19–x30 and its aligned 128-byte frame. The sole
  recoverable vector is current-EL SPx synchronous; exact ELR/FAR, masked ESR,
  SPSR low bits 0x3c5, and first-fault state precede fixed recovery. Execute
  uses the full mask. The linked data sentinel is RET, bounding a missing-NX
  fault. VBAR, DAIF and exception-register readbacks precede success evidence;
  no Rust runs under the temporary VBAR. Unexpected vectors/frames stop and
  cannot become a pass. The fixed text/rodata write targets are private probe
  sentinels, not live instructions used by cleanup.
- x86 preserves r12/r13 and call alignment. After its saved RAX, the PF error
  and RIP offsets are +8/+16. It removes RAX/error before IRETQ; execute-fault
  recovery additionally removes the CALL return address, while a nonfaulting
  RET removes that address itself. The temporary IDT replaces only vector 14;
  fatal IST gates remain. Wrong PC/repeated PF is fatal. Exact CR2 and complete
  status 3/3/17/0 are checked after IDTR/CR2 restoration, with selectors and IF
  verified. The fixed RET-byte writes are harmless even on missing protection.
- Both post paths require retained Active ownership, fixed internal addresses,
  and one attempt. Manifest coverage checks establish probe permissions;
  x86 explicitly excludes 0x20000000. ARM retains the production retirement
  arrangement and exact level-2 translation predicate for that alias. Actual
  CR3/TTBR samples are compared against owned roots and full production walks
  occur before and after the probe, rather than trusting cached reports.
- Production changes extract the existing preparation gates and preserve
  build/verify/activation/post-inspection. x86 performs an additional validation
  before activation; no gate was removed. Probe state, dispatch and resources
  are feature-gated. Feature selection excludes mixed/empty negative cases.
  Pre dispatch exits without takeover; post dispatch follows owned-memory proof
  and ACPI reread. The host requires ABI alignment, exact record order/counts,
  TEST PASS and existing board/lifecycle success, and rejects ordinary failures.
  Independent target/FAT directories and eight images per architecture remain.

No further safety blocker was found within this focused scope.

## Exact per-file unsafe approval

Counts are lexical `unsafe` keywords excluding comments/literals, including
extern blocks, declarations, impls and attributes; global_asm is reviewed
separately rather than counted as an unsafe keyword.

| File | Exact ceiling | Basis |
| --- | ---: | --- |
| arch/aarch64/memory_probe.rs | 4 | extern, fixed call, pre declaration, arena acquisition |
| arch/aarch64/memory.rs | 5 | unchanged existing authority sites |
| arch/x86_64/memory_probe.rs | 6 | three blocks, two unsafe functions, one extern |
| arch/x86_64/memory.rs | 5 | unchanged existing authority sites |
| arch/x86_64/faults.rs | 10 | existing seven plus IDT copy, temporary transaction, CR2 readback |
| kernel/src/main.rs | 16 | existing fifteen plus pre-rejection call |
| kernel/src/probe_store.rs | 0 | safe owned-store adapter |
| kernel/src/memory_probe.rs | 0 | safe records/formatting |
| kernel/memory/src/tables.rs | 0 | safe production preflight |
| xtask/src/memory_probe.rs | 0 | host parser |

Architecture host-test files remain zero. Pending parent policy integration
must add the two probe files, raise faults 7→10 and main 15→16; no reserve
or unrelated increase is approved. These increases have concrete bounded
authority and are not themselves blockers.

## Linked-artifact inspection and remaining gate

Read existing disassembly only, through SSH:

- `spark-2:/tmp/aluminos-x86-probes-20261026/disassembly.txt`: verified the
  fixed operation labels, aligned CALL, PF offsets, IRETQ cleanup, extra execute
  stack pop and fatal branch destination (CLI/HLT loop at probe-end).
- `spark-3:/home/crab/Projects/AluminOS-runs/run.KIejnZII/kernel-execute-data.disasm`:
  verified saved frame, finite targets, execute x28=-1, ESR AND with x28,
  exact frame guards, fixed ERET recovery and restoration/readback sequence.
  The VBAR destination is 2-KiB aligned; source establishes 128-byte slots.

Existing real-feature compile/link evidence remains as documented by the two
architecture workers; this review does not relabel it as hardware execution.
After the parser correction and pending policy/docs/lock integration, the
reviewed mechanism is conditionally ready for the parent's single full
sixteen-guest matrix. Actual faults, restoration and whole-image lifecycle
acceptance remain that matrix's obligation. No additional speculative
hardening or redundant passing runs are requested.

## First-guest correction, parent integration review

The real ARM guest used SPSel0. Initial source rejected it before installing
vectors; diagnostic stage11 recorded expected1/actual0. This was a setup-contract
bug, not a failed permission check. Parent inspected the implementation amendment:
slot0 loads x14=0, slot512 loads x14=512, and both use the same stackless handler.
Before installation, x0 records SPSel<<9 and x1 records 0x3c4|SPSel. The handler
requires x14==x0 and saved PSTATE low10==x1, then the existing exact PC/FAR/ESR and
single-fault checks. No banked-stack mutation was introduced. The record carries
actual x14. Host permits exactly current-EL synchronous slots0/512; asynchronous
and lower-EL slots remain rejected. The precise execute mask remains full64.
Unsafe ceilings unchanged. Focused red-green tests/disassembly are recorded in
arch/aarch64/MEMORY-PROBES.md; guest evidence follows separately.
