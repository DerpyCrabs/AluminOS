# Native fill: independent source review — 2026-10-27

Scope: the private `aluminos_arm_fill_candidate` and a future strong AArch64
`memset` alias to that exact implementation. Read HACKS.md, ADR0101,
`arch/aarch64/memory_ops.rs`, the fill scaffold/provenance and upstream source,
AArch64 entry/context/IRQ code, `kernel/src/memory_fill.rs`, and
`unsafe_budget.toml`. Mapping/copy correctness is outside this review. No builds,
tests, guest execution, delegation, or linked-disassembly verification performed.
The parent owns empirical evidence and final linkage inspection.

## Disposition

The implementation is source-compatible with the stated base AAPCS64,
cooperative-context, assembly-only returning-IRQ, writable Normal-RAM contract.
There is no source-level reason to require saving q0 in the cooperative context
or current IRQ handler. This is conditional source approval of the specific
alias, not approval to enable it now. The candidate is still correctly private.
Guest evidence remains a separate gate; the platform-admission proof below must
also be explicit before a global alias is accepted. A successful guest run on
one machine cannot establish a general loader/higher-EL contract.

## Findings and missing proof

### F1 — Global adoption needs an explicit nontrapping platform admission

`_start` verifies EL1 and SCTLR_EL1.A=0, writes CPACR_EL1.FPEN=3 and executes ISB
before `bl kernel_main`. This establishes the local FP enable ordering for calls
originating in this image. It does not by itself establish higher-EL permission
for FP/SIMD, DCZID_EL0 reads or DC ZVA. The fill README explicitly requires
nontrapping DCZID access and permitted ZVA execution; ADR0101 describes the
DCZID check but does not clearly adopt those permissions as an admission premise
covering every call from first Rust entry onward.

The candidate executes `dup v0.16b,w1` even for length zero. For length >128
whose low value byte is zero, it executes `mrs x5,dczid_el0` before choosing the
fallback. The fallback therefore cannot recover from a trap on that read. The
low-five-bit comparison against 4 correctly checks the prohibition bit together
with the 64-byte block encoding; it is not permission to ignore other traps.

Missing proof: identify the authoritative loader/platform contract permitting
Advanced SIMD and these system/cache operations at EL1, including any higher-EL
interception, before the first possible generated memset call and throughout
all admitted contexts. Alternatively, establish an admission/rejection mechanism
before any affected call. A check performed later in the benchmark is
insufficient. No requirement to support arbitrary unadmitted execution
environments is inferred: if this is already an existing platform contract,
record its source and scope explicitly. Under that contract, this finding is
discharged without a VM-specific branch or forced ZVA configuration.

### F2 — Raw C-int correctness coverage omits the truncated-zero branch

The ABI is correct: `unsafe extern "C" fn(*mut u8,c_int,usize)->*mut u8` supplies
x0, w1 and x2; the code uses only the low byte through DUP/STRB and tests
`w1 & 255` for ZVA selection. It never relies on unspecified high x1 bits.
Source inspection therefore supports negative and out-of-byte-range C ints.

The correctness harness passes raw `0x1ff`, so it does test nonzero truncation
without narrowing in a wrapper. It does not pass a nonzero C int whose low byte
is zero, or a negative int. Missing empirical cases include `0x100` and `-256`
for lengths above 128 (truncated-zero/ZVA selection), plus `-1` for nonzero
truncation. These are proof gaps relative to the broad C-int claim, not observed
implementation failures. Parent should close them before claiming the full
candidate matrix passed.

### F3 — Guard coverage must be described at its actual extent

The correctness loop operates at the beginning and end of the retained guarded
lease. Offset zero places a range directly against each respective outer guard;
other offsets leave checked CANARY bytes. Sizes 0..256 include the 16/64/128
branch boundaries, followed by 511/512/513, 1023/1024/1025, 4095/4096/4097 and
16384. Every correctness call checks the returned destination. Slice borrowing
and the retained exclusive RW lease provide an appropriate call extent.

The measured sizes through 16 MiB are placed at PAGE+{0,1,3}; full-lease canaries
and fill contents are checked outside timing. They are not exact outer-guard
placements. Therefore exact boundary evidence currently stops at 16 KiB, and
the harness does not exhaust all 64 destination residues for each large size.
Missing proof for a claim of exhaustive large ZVA alignment/boundary coverage:
large ranges placed directly against each guard, with all relevant 64-byte
residues across threshold/tail cases. Otherwise narrow that claim and retain
the source bounds argument below. No re-review of mapping internals is implied.

## Source soundness checks

The leaf preserves destination x0 and all callee-saved registers, modifies only
caller-saved x1..x5/q0 and flags, uses no stack and calls nothing. The initial
`hint 34` introduces no register-save requirement. The cooperative switch is an
ABI call: d8..d15 and FP controls are saved/restored; q0 is caller-saved, and no
cooperative switch can occur inside this leaf. The returning IRQ path saves and
restores x0..x5, calls nothing, and touches no SIMD register. Hardware exception
return restores the interrupted control/flags state. Fatal vectors never resume.
This conclusion depends on those current properties, not on interrupts being
unlikely during a benchmark; IRQ callbacks into Rust or preemptive scheduling
would require a new preservation review.

For valid extents, small overlapping stores stay inside [dst,dst+n). The long
path first covers the unaligned prefix. With b=align_down(dst,64), its ZVA loop
starts at b+64 (never before dst); the unsigned biased loop admits blocks whose
end is within dst+n. Explicit final 64-byte stores cover the tail. Other DCZID
encodings take the SIMD-store fallback. This requires ordinary writable Normal
RAM, permitted unaligned accesses and the ordinary valid pointer/extent
contract; it does not permit MMIO or extend ownership into adjacent memory.
No VM identity, timing result, browser score or benchmark-only address alignment
is used as a soundness premise.

Timing obtains an opaque actual function pointer and opaque arguments, calls
indirectly within the clock pair, and verifies afterward. Parent must still
retain final disassembly showing the intended symbols/calls and, after adoption,
that strong memset resolves to the reviewed candidate rather than a competing
builtin. Harness setup `.fill(CANARY)` may itself resolve to production memset
after adoption; it is not an independent reference implementation. Explicit byte
comparisons and guards remain the correctness oracle.

## Exact unsafe budget and adoption gate

Manual source accounting under the ledger's masked-comment/literal rule:

| File | Observed unsafe keywords | Budget |
| --- | ---: | ---: |
| arch/aarch64/memory_ops.rs | 0 | 0 |
| kernel/src/memory_fill.rs | 5 | 5 |
| arch/aarch64/mod.rs | 8 | 8 |
| arch/aarch64/context.rs | 11 | 11 |
| arch/aarch64/interrupt.rs | 33 | 33 |

The fill harness five are the function-pointer type, extern block, slice-view
block and two call blocks. Assembly inclusion introduces trusted behavior even
though its Rust unsafe-keyword count is zero; that is why HACKS.md's independent
review requirement applies. A `.global/.type/.set memset` alias inside the
existing global_asm adds zero unsafe keywords and needs no budget increase.
No policy checker was executed for this review.

Enable only after the parent closes platform admission and the claimed harness
coverage gaps, retains candidate guest correctness/timing evidence, and checks
final strong-symbol resolution/disassembly. Then perform the promised full
application verification after production adoption. This review does not certify
performance, application acceptance, SMP, EL0, SVE/SME PCS or future IRQ behavior.
