# ADR0101 — General native fill primitive

Status: production integration verified. Private, corrected-admission and
production matrices pass. Final linked symbols and early-entry addresses checked.
Full genuine Speedometer completed24.05 and Google/search passed manual review.

Actual-symbol general zero and nonzero fills on retained guarded mappings expose
large costs in the generic compiler_builtins routine. At aligned4KiB native
zero takes138.65ns/call versus Linux libc21.35ns; at1MiB33.66µs versus5.96µs.
Both include calls/timer envelope; repeated buffers are not cold-stream bandwidth.
Baseline run.UwxVYlgl passes full fill/copy/mapping matrices. Linux separately
passes identical fill dimensions with retained raw samples and provenance.

Test the unmodified Arm optimized-routines memset at the same pinned revision as
ADR0100. It uses caller-saved q0 and x0..x5, ordinary unaligned Normal memory,
and DCZID_EL0 to check permitted64-byte DC ZVA before using that path. Other
capabilities use upstream's store fallback; no SKIP_ZVA_CHECK or VM identity
branch. No global memset alias until candidate correctness and timings pass.

Platform premises: assembly entry enables FP/SIMD through CPACR before any Rust
call and rejects SCTLR.A. Cooperative context switches are ABI calls preserving
AAPCS64 d8..d15 and FP controls; q0 is caller-saved and the primitive makes no
calls. The live IRQ handler is assembly-only, modifies/restores x0..x5 and no
SIMD state, and invokes neither Rust nor libc. Fatal handlers do not resume.
Normal RAM valid-pointer/extents contract applies from loader entry onward;
MMIO remains volatile and outside the C memory primitive contract. No change to
FP context, DCZID, mappings or access-control state is made by the candidate.
These premises need independent review before production adoption.

Correctness covers zero/nonzero/C-int truncation, all small sizes/alignments,
large thresholds, exact start/end guards, untouched canaries and return pointer.
Timing uses actual indirect calls, opaque arguments and verification outside the
clock pair. Full application verification follows production adoption. Browser
score is an outcome measurement, never an input to implementation branches.

Review follow-up: the early assembly entry now executes the actual candidate
on256bytes reserved from the inherited valid Normal-memory stack, before any
Rust/generated memory call. It requires16-byte SP alignment and all DAIF masks,
temporarily installs the existing image-owned stackless fatal vectors, calls the
leaf, and restores inherited VBAR before ordinary boot-state capture. Thus any
EL1 SIMD/DCZID/ZVA fault rejects before adoption; higher-EL interception must
provide architecturally valid execution as for the rest of this OS. No particular
hypervisor identity or forced ZVA configuration is used. The instruction path
is exercised from the initial environment; the supported sole-PE platform
requires stable higher-EL permissions thereafter, matching existing register
ownership/admission premises. DCZID is still checked at every applicable call.

The correctness matrix additionally passes raw0x100,-256,-1 values. Exact guard
placement evidence is intentionally bounded to16KiB; measured large ranges have
full checked canaries, not a claim of exhaustive large64-byte-residue coverage.
The upstream source bounds argument and those distinct coverage levels remain
explicit. No further preservation mechanism or speculative platform redesign.

Acceptance evidence: run.ADDfLTvK private comparison, run.wMJCPZdK corrected
admission/raw-int tests, run.Bh0VM1VO production matrices and linked disassembly,
run.RdzV3kTk genuine Speedometer, run.xG90AvQY genuine Google/search. Source-policy
and native-contract checks pass in run.7UruSpop. Raw diagnostic browser statuses
remain unverified and manual evidence is separate. Full application score did
not improve over24.25; primitive speed is not application attribution.
