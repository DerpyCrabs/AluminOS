# x86-64 additive publication

Status: implementation and isolated host/compile evidence; independent review and
parent-owned real guest probe remain required. No whole-4K acceptance claim.

`pub unsafe fn Active::extend_mapping(&mut self, Mapping) -> Result<InspectionReport, Error>`
uses the existing architecture Error. Existing takeover, display claim and
immutable FrameOwner coverage remain. It is an explicit unsafe entry, not a safe
arbitrary mapping capability. See the [ARM/shared contract](../aarch64/MAPPING.md)
for bounded admission, recovery, poisoning, permanent storage, 64-write planning,
actual store tests, static retained coverage and caller stack requirements.

## x86 controls and effective cache types

Sole Intel architectural-model bootstrap CPU at CPL0, IF=0, installed fatal
GDT/IDT/TSS resources, nontrapping MSRs and no migration/concurrent mapping/control
changes are mandatory. The exact original root, PAT, EFER and entire supported
MTRR snapshot are re-read and checked. CR0/CR4 changes are rejected except the
existing FP setup's clearing of EM/TS and setting OSFXSR. Mapping-relevant controls,
especially PCIDE and PGE, remain disabled. Actual CR3 is re-read after publication;
root values are never silently masked. The strict format and fatal resources are
validated before and after, including the display PAT slot when present.

Normal extensions must have existing retained Normal RW/NX physical coverage and
pass live MTRR WB validation. Device extensions require live PAT slot 3 exactly
UC (type 0, not UC-minus), plus defined MTRR resolution over the complete requested
physical range. The existing bounded production MTRR resolver is reused via
`verify_framebuffer`: despite that name, its numeric predicate establishes defined
MTRR overlap resolution; it does not itself set PAT or grant framebuffer authority.
PAT UC then combines with every supported defined MTRR type as UC. Undefined
variable overlaps, malformed masks, unsupported MTRR models and changed cache
state fail closed. The original exact MTRR snapshot equality also preserves prior
Normal and display proofs. No PAT/MTRR register is rewritten.

Basis: [Intel SDM Vol. 3A, table 13-7 and translation invalidation](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf).
Cache checks still do not authenticate resource ownership: caller must reject
MMIO overlaps with ALL RAM, including unmapped RAM, and establish compatibility
of surviving physical aliases. RAM aliases require owned Pages retained forever,
with no conflicting HHDM slice/reference access while the alias is used. No user
permission, executable, SMP or interrupt-enabled mapping support is claimed.

## Publication

New tables are completely initialized while unreachable through the existing
private Store. The same-arena Publication token checks every destination before
any publication store, then uses aligned 64-bit volatile writes to previously
zero entries only. x86 coherent WB ordering makes initialized child tables visible
before their parent stores; no generic or architecture-neutral barrier is used.

The callback then performs `MOV CR3, unchanged_root` with PGE=PCIDE=0 and no
no-flush bit. This serializing operation invalidates the applicable non-global
TLB and paging-structure caches. Inline assembly has no `nomem`, preserving
compiler ordering. The reload is performed even if publication returns an error.
Actual CR3 and control/cache state are checked again, and the new tree is strictly
inspected against the fresh actual root before Active accepts the new report.

Preflight rejects restore the exact original owner without writes. Any error after
staging consumes the wrapper and leaves Active poisoned. Static backing is never
freed or recycled; display claim and further extensions reject. The caller must
fail closed, preserve permanent backing and never infer rollback from Result.

## Evidence and limits

The shared focused tests on isolated Spark3 pass using both real encoders and the
actual private store publication boundary; privileged x86 paths are compile and
disassembly evidence only. The same RED/GREEN logs and source snapshot described
in [ARM MAPPING.md](../aarch64/MAPPING.md) apply. Current parent main includes its
real Pages low-VA probe and optional GTDT/IORT reads. No QEMU was run here.

```sh
cargo rustc -Zbuild-std=core,alloc -Zbuild-std-features= --locked \
  -p aluminos-kernel --bin aluminos-kernel --release \
  --target x86_64-unknown-none --target-dir target-x86_64 -- --emit=asm,link
```

The linked kernel disassembly is `x86_64.disassembly` beside `x86_64-build.log`
under `/tmp/aluminos-arch-mappings.SJD3dPcg`. The backend's nested stack path is
below approximately 192 KiB with W=64; the measured main frame is about 186 KiB.
Integration requests a bounded 512 KiB bootstrap stack (ADR-0017), retaining the
full reservation, instead of the earlier proposed caller refactor. Actual guest
mapping/display coexistence remains required for runtime acceptance.

Exact unsafe ceiling: `arch/x86_64/memory.rs` **14** (previous 10), adding the unsafe
extension entry, publication/reload block, private MSR read and control capture.
Shared store **9**, focused test file **5**. Parent owns budget edits and independent
review. No generic tables/manifest changes were needed.
