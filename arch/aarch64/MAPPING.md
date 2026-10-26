# AArch64 additive publication

Status: implementation and isolated host/compile evidence; independent review and
parent-owned real guest probe remain required. No whole-4K acceptance claim.

`pub unsafe fn Active::extend_mapping(&mut self, Mapping) -> Result<InspectionReport, &'static str>`
is the stable entry. Existing takeover, display claim, root/report and immutable
RAM coverage APIs remain. No safe mutable table access is added.

Admission permits only RW/NX Normal ranges already covered by original retained
Normal RW mappings, or Device ranges disjoint from known retained RAM/framebuffer.
The generic manifest additionally rejects any existing VA (including identical
requests), incompatible physical aliases, unsupported geometry and exact arena /
manifest / write-list exhaustion. The initial request cap is 64 leaves; the actual
64-write limit includes new ancestors, so a fresh sparse tree can accept fewer.
Preparation calls the frozen recoverable API; errors restore the exact owner with
zero writes. Existing descriptors and permanent FrameOwner RAM coverage survive.

## Authority and ordering

The caller is the sole PE at EL1 with DAIF=0x3c0, nontrapping register/maintenance
access and the existing transition's stable higher-EL/stage-2/VMID contract.
Authenticate physical ownership: consume/retain Pages, prevent existing slice
access before lending a new alias, and retain backing forever. For MMIO reject
ALL RAM including RAM absent from the virtual manifest, authenticate the device
reservation, and establish compatibility of all physical cache aliases. Numeric
manifest acceptance cannot establish any of those obligations. This API is not
for SMP, enabled interrupts, user permissions or executable extensions.

The original MAIR/TCR/SCTLR/MMFR0/MMFR3/EL, fatal VBAR, masked DAIF and BOTH TTBRs
must match the retained post-takeover observation. SP need only remain aligned;
CPACR FP setup does not affect translation and is not falsely frozen. The format
is revalidated both before and after publication, with the display slot retained.

The store initializes complete new pages while they remain unreachable. The
private noncloneable Publication token comes from the same acquired permanent
arena before the store is consumed by build. It checks the whole write list
before publication: arena identity, allocated old table ID, aligned physical-page
identity, slot bounds, duplicate destinations, expected zero, observed zero and a
valid new descriptor. No valid descriptor is replaced. Numeric checks have no
standalone access authority; only this private token can dereference arena memory.

The callback executes:

```text
new-page initialization (unreachable, ordinary coherent WB stores)
DSB ISHST
checked aligned 64-bit volatile stores into old invalid slots
DSB ISHST
TLBI VMALLE1IS
DSB ISH
ISB
fresh register readback; strict full-tree inspection against actual TTBR0/TTBR1
```

There is no TTBR write or break-before-make replacement. The initial DSB orders
new children before parent publication. The second completes descriptor visibility
before the conservative full EL1 stage-1 invalidation; the final barriers complete
maintenance and synchronize the executing PE. No `nomem` compiler escape is used.
The callback runs maintenance even if the private publication guard returns an
error. Coherent WB Inner Shareable table memory is a caller premise. Basis:
[Arm memory management, TLBs and changing translations](https://documentation-service.arm.com/static/68e680a2587fd957f5efd742).

After staging begins, any error leaves the Active table option empty (poisoned).
No static storage is released; extension and display claim reject that owner.
The cached report is the last successful report, not new evidence after poisoning.
Caller must fail closed and retain all backing. Success installs the newly verified
owner and refreshes the report from actual roots. Long-lived display borrows should
begin after extension; their API and original framebuffer mapping remain unchanged.

## Bounds, stack and evidence

W=64 uses no dynamic allocation. A final verified owner is 20,592 bytes; its
prepared plan and recoverable Result are each 51,856 bytes with P=N=512. Original
retained coverage lives in one-shot permanent static metadata rather than another
20 KiB Active value. Explicit non-inlined preflight/publication phases prevent
large planner temporaries from sharing one caller frame under LTO.

The linked production backend's nested path is below approximately 192 KiB,
including the strict inspector and four-level walker. The measured main frame is
about 132 KiB. Integration requests a bounded 512 KiB bootstrap stack on both
architectures (ADR-0017), with the full boot reservation retained. This replaces
the earlier proposed caller refactor. Guest mapping/display coexistence remains
the runtime acceptance gate; compile evidence alone does not establish it.

All execution: isolated Spark3 (`spark-3`, hostname `spark-acb5`) at
`/tmp/aluminos-arch-mappings.SJD3dPcg`. RED uses committed architecture/store code
from 6b0a291 plus the frozen generic extension prerequisite and new test file;
missing production publication/admission APIs cause compile failure (exit 101).
GREEN uses the implementation and current parent main/firmware/test wiring.
`cargo test -p aluminos-platform-tests mapping_tests -- --nocapture` passes three
focused tests: admission, arithmetic identity guard, and real permanent-arena
publication/recovery through BOTH production encoders. It also tests whole-list
rejection before writes, valid-entry overwrite rejection and immutable one-shot
metadata. Host tests never execute privileged maintenance instructions.

Production build (pinned nightly-2026-10-26):

```sh
cargo rustc -Zbuild-std=core,alloc -Zbuild-std-features= --locked \
  -p aluminos-kernel --bin aluminos-kernel --release \
  --target aarch64-unknown-none --target-dir target-aarch64 -- --emit=asm,link
```

`llvm-objdump -d --demangle --no-show-raw-insn` of the linked kernel is retained as
`aarch64.disassembly`; it includes the actual new backend, maintenance sequence,
unchanged-root readback and stack prologues. Logs: `red.log`, `green.log`,
`aarch64-build.log`. No local tests, unrelated suites, agents, commits or QEMU.

Exact unsafe ceilings for parent policy review: `arch/aarch64/memory.rs` **12**
(previous 10); shared `kernel/src/boot_store.rs` **9** (previous 5);
`tests/architecture/src/mapping_tests.rs` **5** (new). Architecture entry/publication
are the two new ARM sites; store adds one-shot metadata initialization and three
publication sites. Test sites access only the real test-owned static arenas.
