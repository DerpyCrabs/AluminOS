# x86 owned-root boundary

Status: integrated and exercised in the positive guest matrix; negative probes
and takeover acceptance remain pending. See
[the runtime audit](../../audits/2026-10-26-positive-takeover-runtime.md).
The implementation evidence below records the earlier isolated validation.
Independent source/instruction review and positive boot evidence are recorded
in that audit. No M0 re-acceptance, ledger deletion or permission-probe claim follows.
Foundation: `e0cfec1`, ADR-0006, memory-design/foundation and boot-state audits.

## Parent-facing API and ownership

Expose `faults`, `paging` and `transition` as siblings in the architecture module when
integrating. `transition` includes its pure `cache` submodule itself; do not add a
second cache module. No kernel module/build/policy changes are made here.

- `transition::cache::Range { start, end }`: half-open physical byte ranges.
- `validate(normal: &[Range], arena: &[Range], normal_slot, device_slot)` reads
  actual registers and returns `Validated` borrowing these exact slices.
- `Validated::snapshot()` supplies the actual control/PAT/width fields for
  `paging::Format::new`. Its `uniform_wb_mtrrs=true` applies only to this verified
  coverage; it is not a claim that the machine has globally uniform WB memory.
- `unsafe faults::install_fault_resources() -> Result<faults::Installed, faults::Error>`
  installs one-shot image-owned GDT/TSS/IDTs and emergency stacks. Retain its
  noncloneable, !Send/!Sync token in the permanent active owner.
- `faults::storage_extent() -> (u64, u64)` reports the half-open virtual backing
  extent; `faults::fatal_address() -> u64` reports the image code entry.
- `unsafe activate(&validated, root_pa, &installed) -> Result<u64, Error>` first
  checks installed GDTR/IDTR/TR/CS/SS/DS/ES and IF, then re-reads and compares
  complete captured state, rechecks cache coverage, verifies aligned in-width
  root membership in the arena, replaces CR3 and returns actual CR3 readback.

The parent supplies **every retained Normal mapping's physical extent** and
**every arena page**, including spare backing. For the proposed parent allocation,
include both the 512-page final arena and the separate 8-page transition arena.
Image retention alone does not prove cache policy or exact physical identity.
Both slices must be nonempty; each has a maximum of 4096 ranges. Entries must be
page-aligned, nonempty, nonwrapping and within implemented physical width.
Overlaps/repeated physical aliases are fine for cache checks; generic manifest
validation still checks virtual overlap, physical W^X and alias attributes.

Parent consumes its noncloneable verified permanent Store and proves physical
identity; no numeric root or safe encoder/store implementation confers that
ownership. Every reachable table must be allocated owned storage. Every Normal
leaf must be in the verified physical coverage, all table pages in arena
coverage, and all entries must use exactly the returned Format and non-global
4 KiB descriptors. This tranche admits no Device leaves: x86 UART is port I/O.
The selected UC PAT slot is validated for encoder compatibility, not permission
to introduce a new MMIO model. No builder or arena is duplicated here.

`Error::Cache(NonWb { start, end, types })` reports the first offending interval,
where `types` contains one bit per matching MTRR type code. It includes undefined
mixtures rather than inventing a result for them. Parent must report/reject a
required non-WB Normal mapping. It may omit an independently established unused
hole before rebuilding/revalidating, but must never silently change a retained
range to WB or trim required coverage. Malformed/unsupported cache inputs fail
before root replacement.

## Supported actual hardware

CPUID must identify GenuineIntel, provide extended leaf 0x80000008, physical width
32..52, and MSR/PAE/MTRR/PAT/long-mode/NX features. RDMSR uses only feature-gated
architectural indices. AuthenticAMD (including a QEMU CPU advertising that vendor)
is rejected: AMD SYSCFG/TOM2 and encryption semantics have not been reviewed.
Parent must verify the test CPU vendor; no guest CPU setting is changed here.

`paging::Format::new` enforces the same live CR0/CR4/EFER predicate as the pure
encoder: PG/PE/WP/PAE, LME/LMA/NXE; no CD/NW, LA57, PCIDE, PGE, SMEP/SMAP,
protection keys, CET or LASS. PAT slot zero and selected Normal slot must be WB;
selected Device slot must be UC. Initial CR3 is additionally checked for width,
alignment and **zero PWT/PCD**; no PCID, no-flush or LAM fields are accepted. New
CR3 uses the same zero-low-bits policy and must fit wholly inside a checked arena
range. No control bits, PAT entries or MTRRs are rewritten.

MTRRCAP must advertise fixed ranges and at most 16 variable pairs. WC support
is checked for WC entries. Additional capabilities such as SMRR may coexist. Default must be exactly `0xc06` (enabled
fixed+variable model, default WB). All 11 fixed registers and all advertised
variable pairs are read; no truncation. Enabled variable ranges must have legal
memory type, no reserved address/mask bits, contiguous power-of-two masks and
aligned bases. Disabled pairs do not participate. Fixed ranges override variable
ranges below 1 MiB. Validation advances through at most 88 fixed cells and 32
variable boundaries per input range, independent of its byte size. With PAT WB,
only an all-WB matching set is accepted. UC dominance, WT/WB overlap, WC/WP and
undefined mixtures all reject WB coverage.

The audited actual input is cap `0x508`, default `0xc06`, eight variables:

```
0: base 0000000080000000 mask 000000ff80000800 (UC)
1: base 000000c000000000 mask 000000e000000800 (UC)
2..7: disabled
fixed 250/258: 0606060606060606
fixed 259,268..26f: 0000000000000000
```

Thus `[0xa0000, 0x100000)` is actually UC, despite default WB. Tests use these
values, not an unconditional software assertion. Normal retained RAM must avoid
that hole and the two variable UC intervals. Their presence is not itself an
error if none of the requested retained/arena coverage intersects them.

## Implemented owned descriptor resources and integration preconditions

`faults.rs` now implements the resources; parent no longer has to promise an
absent descriptor installer. Invoke `install_fault_resources()` on the bootstrap
CPU before `validate()`. Its one-shot AcqRel atomic claim has no reset/release
operation, and all storage remains permanent even if the returned token is
subsequently dropped or installation fails. Private UnsafeCell backing has no
public mutable references; CPU TSS/GDT/IST writes do not alias Rust references.
The object is 64 KiB (16 image pages), including its claim flag, 64-entry GDT,
two 256-entry IDTs, 104-byte TSS and three 16 KiB emergency stacks. Parent verifies
`storage_extent()` lies wholly inside the image and maps it RW/NX in both roots.
The fatal address must be image RX, retained at the same VA. No physical-address
claim is inferred from these virtual numeric extents.

The installer reads GDTR and CS, checks selector 8..480, GDT rather than LDT,
RPL/DPL zero, a present long-mode code descriptor (L=1,D=0), and checked readable
GDT descriptor bounds. It rejects IF=1, nonzero FS/GS selectors and enabled CET.
Its unsafe preconditions include single-CPU CPL0, a readable inherited GDT,
healthy fully retained live stack, permanent writable image backing, no TLS or
segment-base-dependent execution, and no concurrent/reentrant descriptor or
control mutation. These checks cannot catch an unmapped inherited GDT or stack.

Installation avoids a mismatched selector/IDT/TSS window:

1. Initialize both complete IDTs and GDT/TSS before any descriptor-register write.
   Each bootstrap IDT gate uses the validated **current** CS selector and IST=0.
   All 256 target the owned four-byte fatal assembly entry. Load this IDT first:
   it works under the still-current firmware GDT without requiring a firmware TSS
   for same-CPL delivery. A fatal event now uses the existing healthy live stack.
2. Load the owned GDT, which preserves that same CS selector with an owned
   accessed ring-0 long-mode code descriptor. Far-return to reload CS. Load
   DS/ES/SS with owned accessed data selector `0x1e8`. No FS/GS reload is needed
   because only zero selectors are admitted and TLS is excluded.
3. LTR loads owned TSS selector `0x1f0`; its descriptor is initially available,
   then hardware marks it busy in permanently writable backing. The I/O bitmap
   offset equals the TSS size (104), outside its limit (103). No user entry or
   privilege transition is supported; RSP0..2 are unused.
4. Only after LTR, load the final owned IDT. Its NMI (#2), #MC (#18) and #DF (#8)
   gates use separate IST1/2/3 stacks respectively. Other gates use the retained
   live stack. Both IDTs are complete immutable publications; no live gate is
   edited in place. Read back GDTR/IDTR/TR and segment selectors before returning
   `Installed`. The CR3 boundary requires this token and repeats that readback.

The fatal entry masks interrupts and records a terminal fault. A supervised
boot publishes the validated firmware reset port for a stackless reset here.
The entry ends in a HLT loop if execution continues. It uses no Rust prologue,
stdio, stack parsing, calls or IRET. Exceptions never resume. CLI does not mask NMI,
#MC or synchronous faults. Before final IDT installation, corrupted live stack
handling is unsupported; afterwards dedicated emergency stacks contain those
three vectors. These finite 16 KiB stacks have no guard holes in this all-image
mapping and are not a general nested-interrupt service. Repeated machine failures
that prevent exception delivery remain outside the supported failure model.

Both roots must retain the entire instruction/return path, every live stack
frame (the full classified bootloader reservation, not a sampled SP), referenced
data/GOT, the whole descriptor/IST extent, fatal code and table access aliases at
identical VAs with correct permissions. No migration, SMP, raw alias mutation,
descriptor reload, SMM-visible change to validated state, or re-enabling IF is
allowed while relying on the token. Caller consumes the verified table owner and
keeps the active owner permanent. `Result` cannot catch #PF/#GP or make an invalid
physical root safe.

Later permission tests require bounded owned test handlers with expected vector,
error/address checks and explicit verdicts. The fatal halt, timeout or triple
fault is never a passing fault probe. No scheduler/IRQ/APIC framework is added.

## Instruction contract and primary reference

Pinned primary source: Intel SDM **325462-085US**, combined edition at
[content ID 835781](https://cdrdv2-public.intel.com/835781/325462-sdm-vol-1-2abcd-3abcd-4.pdf).
Vol. 3A §13.11.2–4.1 defines fixed/variable MTRRs and precedence; §13.5.2.2,
Table 13-7 and §13.12.3 define effective MTRR/PAT type and selection. The WB-only
predicate follows that table and rejects every undefined intersection.
Vol. 3A §5.9.2 covers paging-structure memory types; §5.10.4.1 covers MOV CR3
invalidation. §3.5 and Chapter 6 cover descriptors and interrupt delivery.

With PCIDE=0, MOV CR3 invalidates non-global PCID-zero translations and its
paging-structure caches. PGE=0 excludes retained global translations. Omission of
`nomem` from asm provides a compiler memory barrier; x86 WB ordering plus the
serializing root load publishes initialized tables on this single CPU. No WBINVD,
PAT rewrite or general PCID/global invalidation machinery is introduced.

Reviewed optimized isolated object sequence (offsets within activate):

```
4a0 pushfq
4a1 pop rcx
4a2 test rcx, 0x200
4a9 jne 4b4             # IF set: no CR3 write
4ab mov cr3, r13
4af mov rax, cr3
4b2 jmp 4b6
4b4 xor eax, eax
4b6 test ecx, 0x200
4bc jne <Controls>
4be cmp r13, rax
4c1 jne <Readback>
```

No call or spill between the root write and readback. Compiler-generated code
before/after uses the retained stack and image normally; this is a returning
boundary, not a stack-switch trampoline. Final linked kernel disassembly still
needs review; isolated object proof is not final-image proof.

The combined object's installer sequence at offsets `307..32d` is LIDT bootstrap,
LGDT, PUSH current selector / LEA continuation / PUSH continuation / RETFQ,
MOV DS/ES/SS (`0x1e8`), LTR (`0x1f0`), LIDT final. No call interrupts that sequence.
The fatal symbol is exactly four bytes; LLVM symbol size for OWNED is `0x10000`.
Independent review must inspect this source and final linked-image code too.

## Evidence and exact unsafe ceilings

All compilation/tests ran only on Spark2, in
`/home/crab/Projects/AluminOS-runs/x86-transition-focused/`. Local retained evidence:
`target/x86-transition-proof/{combined-green.log,faults-red.log,toolchain.txt,source-proof.sha256,disassembly.txt,harness.s,harness.rs}`.
The pinned SDM PDF/text is cached there as source-reading evidence.

Focused red: initial `cache::verify` placeholder returned Ok, causing five of six
cache tests to fail on Spark2 before implementation. Green: all fifteen tests pass
(eight cache, two control/root and five descriptor tests) in an isolated aarch64 host harness
using the actual pure x86 paging encoder and memory crate. An added edge fixture
initially used a 1 MiB mask where it intended 4 KiB; it was corrected and the
full focused set rerun. Descriptor red was three failures out of four tests
against placeholder encoders; the implemented encoders pass, with an additional
all-256-vector/dedicated-IST test. Target compile uses `x86_64-unknown-none`, opt-level 2,
`--emit=asm,obj`, with LLVM objdump. This compiles actual hardware paths; host
tests do not execute privileged instructions. Host-only dead-field warnings
reflect the cfg-excluded activation path. No aggregate or guest claim is made.

Reproduce inside that retained Spark2 directory:

```
rustc +nightly-2026-10-26 --edition=2024 --test harness.rs --extern aluminos_memory=libaluminos_memory.rlib -o transition-test
./transition-test
rustc +nightly-2026-10-26 --edition=2024 --crate-type rlib --target x86_64-unknown-none -C opt-level=2 --emit=asm,obj harness.rs --extern aluminos_memory=libaluminos_memory_x86.rlib
llvm-objdump -d --demangle harness.o
```

Exact requested policy ceilings (parent owns policy edits):

- `arch/x86_64/transition.rs`: **4 unsafe tokens**: one private RDMSR asm block,
  one read-only control-register asm block, the `unsafe fn activate` declaration,
  and its final IF-check/CR3-write/readback asm block. CPUID is a safe intrinsic
  on the pinned nightly; no unsafe wrapper.
- `arch/x86_64/faults.rs`: **7 unsafe tokens**: the single-writer Sync impl,
  assembly-symbol extern declaration, read-only machine/descriptor-register asm,
  unsafe installation function declaration, exact inherited CS descriptor read,
  one-shot backing initialization block and descriptor-install assembly block.
  The separately audited trusted surface also includes the four-byte global_asm
  fatal entry, which contributes no `unsafe` token under the existing checker.
- `arch/x86_64/cache.rs`: **0**, explicitly forbids unsafe code.
- `arch/x86_64/boot_state.rs`: **2**, after the separately authorized removal of
  its obsolete CPUID unsafe wrapper; no other diagnostic logic changed.

These are proposed integration ceilings pending independent review, not changes
to policy or a reason to retain unused unsafe. No agents, commits, kernel edits,
builder duplication, scheduler, interrupt framework or APIC work were performed.

The authorized boot diagnostic CPUID cleanup also compiled on Spark2 through
`boot-harness.rs` (`#![no_std]; pub mod boot_state;`), with hashes in
`boot-state-proof.sha256`. An initial standalone invocation lacked the no_std
crate wrapper and failed; only the corrected harness is compile evidence.

## Limine selector correction

The pinned Limine protocol explicitly enters with FS/GS selectors 0x30 and bases
zero. The initial installer incorrectly admitted only zero selectors. A host
regression against the extracted production predicate failed for (0x30,0x30).
The installer now admits the documented pair (or both already zero), then clears
both selectors after installing its bootstrap IDT and before replacing the GDT.
Post-install verification still requires both selectors zero. No TLS or nonzero
segment bases are supported. The existing assembly block owns these writes;
unsafe-site counts do not increase. Parent integration review and actual guest
execution must cover this correction.
