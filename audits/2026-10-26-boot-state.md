# Actual boot-state diagnostic experiment — 2026-10-26

Status: **both-target aggregate boot verification completed; independent review
pending separately**. This is an input-gathering experiment for ADR-0006, not acceptance of
owned tables, supported boot state, activation, or an architecture milestone.

## Boundary and interpretation

`kernel_main` first calls `arch::boot_state::capture()`. The returned value owns
copies of the observations. Its `report(&mut console)` runs after console
construction, but reads no architectural registers. This distinction matters on
ARM: existing console construction changes TTBR0, TCR and MAIR. Reported values
are the pre-console snapshot, not the post-console state. The existing `_start`
has already enabled ARM SIMD, or aligned the x86 stack; this is not a snapshot of
every machine register at the first bootloader-to-kernel instruction.

SP is sampled inside `capture`, after any compiler-generated prologue. It is
printed as `sp-sample` with `extent=unknown`; neither the requested 64 KiB stack
size nor this sample establishes the whole live stack extent. No inferred stack
range or ownership claim is made.

ARM reports CurrentEL, TCR_EL1, SCTLR_EL1, MAIR_EL1, TTBR0_EL1, TTBR1_EL1 and
ID_AA64MMFR0_EL1. x86 reports CR0/3/4, CPUID leaf bounds, feature words, optional
physical width, NX/PAT feature bits, and CPUID-gated EFER/PAT reads. MTRR reads
require CPUID MSR+MTRR: capability/default-type, at most 16 variable base/mask
pairs, and the 11 fixed-range registers only when MTRRCAP advertises them.
Variable count and truncation are explicit. This bounded raw summary does not
resolve overlapping MTRRs or prove effective memory types; truncation forbids
treating it as complete input for such a decision. No control register, MSR,
page-table descriptor, TLB, or hardware mapping is changed by this module.

Generic output adds Limine image physical/virtual bases, HHDM offset and the
existing bounded firmware intervals (at most 128, arithmetic overflow checked
before storage). These intervals retain the existing ACPI classification and
validation contract; they are not a full classified mapping manifest, a proof
of page alignment/non-overlap, or a validation of every memory-map entry.

Every architecture report ends with `support=unvalidated`. Raw observation is
deliberately separate from the future predicate that must reject unsupported
geometry/control state before activation. No predicate is silently relaxed and
no paging consumer, daemon, allocator or takeover is introduced.

## Unsafe review request (policy owned by parent)

Proposed exact new ceilings in `unsafe_budget.toml`:

- `arch/aarch64/boot_state.rs = 1`: one read-only assembly block; `_start` admits
  EL1 only. All outputs are ordinary owned integers. No pointer dereference.
- `arch/x86_64/boot_state.rs = 3`: CPUID intrinsic wrapper (available in x86-64),
  one CPL0 control-register/SP assembly block, and one private RDMSR helper.
  Every helper caller uses a known architectural MSR after its relevant CPUID
  or MTRRCAP feature check; variable indices are bounded by the reported count.

Both assembly blocks preserve stack/flags and omit `nomem` to retain a compiler
memory barrier across capture. The safe private MSR helper is not a public
arbitrary-MSR API. No existing file's unsafe count increases. This agent did
not edit policy; independent review of these additions remains required.

## Red/green evidence

First added `scripts/test-boot-state.py`, which requires a unique architecture
marker, complete start/end ordering, sampled-SP label, register fields,
capability/MTRR summary presence, image/HHDM placement and output before the
normal guest verdict. It checks diagnostic presence, not supported-state truth.
It supplements rather than replaces the ordinary harness verdict/provenance.

Before adding the Rust diagnostics, ran the verifier using Python on the
approved runners against their retained historical positive boot logs:

- spark-3, ARM:
  `/home/crab/Projects/AluminOS-runs/run.xp38qFGE/target/xtask/logs/run-1793007699946928474-261047/aarch64-Pass-1793007701773721765-261047/serial.log`
- spark-2, x86:
  `/home/crab/Projects/AluminOS-runs/run.ZLco08nQ/target/xtask/logs/run-1793007719694745961-3829803/x86_64-Pass-1793007721832631148-3829803/serial.log`

Both exited 1 with `FAIL: missing or duplicate boot diagnostics marker`.
Reproduced outputs are retained locally in `target/boot-state-red/aarch64.log`
and `target/boot-state-red/x86_64.log`. Rust formatting was performed on spark-3.
No local or spark-1 build/test/guest execution was performed.

The parent's completed normal aggregate matrix supplies green evidence. The
harness now invokes `scripts/test-boot-state.py` automatically for every guest;
both runner session logs record successful diagnostic checks for both positive
and deliberate-failure images, alongside successful host/policy and linked-image
checks. The deliberate `TEST FAIL` is the expected negative control, not an
aggregate failure. No duplicate execution was performed for this audit update.

Retained local evidence roots:

- ARM/KVM, spark-3:
  `target/remote-evidence/spark-3/run.JN3upABL/logs/run-1793010301485980748-733511/`
  with guest directories `aarch64-Pass-1793010303191766606-733511` and
  `aarch64-Fail-1793010309478252307-733511`.
- x86/TCG, spark-2:
  `target/remote-evidence/spark-2/run.SygMGScI/logs/run-1793010321235152644-103038/`
  with guest directories `x86_64-Pass-1793010322952051995-103038` and
  `x86_64-Fail-1793010327342846383-103038`.

Read all four `serial.log` and `result.txt` files. ARM results are `Ok(Pass)` and
`Ok(Fail)`, both exit 0 with QMP `guest-shutdown`; x86 results are `Ok(Pass)` with
exit 33 and `Ok(Fail)` with exit 35. All four record `timeout=false` and no
rejected lifecycle event. Serial diagnostics precede each expected verdict and
all four report ABI stack alignment true. Each guest directory retains commands,
QMP, firmware/image hashes and provenance; the corresponding runner `session.log`
retains the successful verifier invocations.

Both run provenance files identify source-manifest SHA-256
`35ec2494f6ff329603b2908d08f040cdcc9c478505892a166612c0855e80e267`,
nightly-2026-10-26, rustc `76456a688bc0ed897fa23a677d4ddb5b3fdb575a` and LLVM
23.1.4. Kernel SHA-256 values in the respective `image.sha256` files are:

- ARM Pass: `b0771aa9022fc47d559d77e8bcf23923dec7115db72167f458096e81f505c49d`
- ARM Fail: `0ee33eb41bc0499f4a46d837703db3a0c031b88af15acbc2fceeea8e58c7ffb6`
- x86 Pass: `611bec2d82492caed4f53236da891c2ad58aab5afdcd21056969d7f9d15a904d`
- x86 Fail: `cb3d86e6d9c1e67050a21173b0a2df1406fbadd0ef79a3232ce6e01facc85152`

## Observed state and remaining decisions

Within each architecture the Pass and Fail logs show identical captured register
values and placement. These observations describe these four boots only.

ARM reports CurrentEL `0x4` (EL1), TCR_EL1 `0x00000002b5103510`, SCTLR_EL1
`0x0000000030d0199d`, MAIR_EL1 `0xff`, and ID_AA64MMFR0_EL1
`0x2100022200101122`. TCR's size/granule fields describe two 48-bit VA halves
using 4 KiB granules, with a 40-bit configured PA size. This is relevant input
to the planned geometry predicate, not validation of all TCR/SCTLR/feature
interactions. MAIR byte 0 is `0xff`; remaining bytes are zero at capture, before
the console's existing lower-half changes. Initial TTBR0/1 are respectively
`0x5fa50000` and `0x5fa4f000`; these are inherited roots, not owned-table evidence.
SP sample is `0xffff00005fa60df0`, image PA `0x5fa67000`, image VA
`0xffffffff80000000`, and HHDM `0xffff000000000000`. Four firmware intervals are
printed. Neither those intervals nor the sampled SP prove complete stack or
bootloader-response coverage.

x86 reports CR0 `0x80010011`, CR3 `0x1fe11000`, CR4 `0x20`, EFER `0xd00`, PAT
`0x0000010500070406`, physical width 40, and CPUID NX/PAT true. The observed
control bits have paging/WP/PAE and long-mode/NXE enabled, with LA57, PCIDE and
PGE clear. These observations fit those individual proposed preconditions;
they do not certify the full activation contract or legal root/table contents.
SP sample is `0xffff80001fe2bbc0`, image PA `0x1bc0c000`, image VA
`0xffffffff80000000`, and HHDM `0xffff800000000000`. Nine firmware intervals are
printed. CR3 remains an inherited root and SP remains only a sample.

The x86 MTRR summary is complete within the diagnostic bound for these boots:
capability `0x508`, default-type `0xc06`, eight advertised variable pairs, eight
captured, `truncated=false`, plus all 11 supported fixed registers. Default WB
does **not** imply globally uniform WB. The default register enables MTRRs and
fixed ranges. Fixed registers `0x250` and `0x258` contain repeated WB type `0x06`,
while `0x259` and `0x268..0x26f` contain UC type `0x00`: the fixed-range input
therefore specifies UC over `[0xa0000, 0x100000)` despite default WB. Variable
pairs 0 and 1 also have valid masks and UC type; pairs 2 through 7 are disabled.
The raw variable base/mask values are retained in both serial logs.

A later mapper must reconcile inherited MTRRs with PAT selections and classified
physical ranges before claiming effective WB or device attributes; selecting a
WB PAT entry alone is insufficient. This audit does not implement that resolver,
approve arbitrary aliases, or authorize mapping reserved holes. Successful
diagnostic boots establish actual inputs and preserve the existing harness
controls; they do not establish owned 4 KiB takeover, supported-state validation,
permission enforcement, or milestone acceptance. Independent preparation review
is active separately; this implementation audit is not self-acceptance.
