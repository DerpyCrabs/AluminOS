# EL1 two-half root transition

Status: integrated and exercised in the positive guest matrix; negative probes
and ADR-0006 acceptance remain pending. See
[the runtime audit](../../audits/2026-10-26-positive-takeover-runtime.md).
The isolated implementation evidence below predates integration. Its foundation
was `e0cfec1` and the 2026-10-26 memory-design/foundation audits.

## Stable boundary

`transition::switch_roots(empty_pa, temporary_lower_pa, final_upper_pa,
final_lower_pa, low_entry_va, low_vectors_va)` is an unsafe C-ABI foreign
function taking six `u64`s in x0..x5, returning `()`. Its implementation is solely
`global_asm!`; there is no Rust wrapper or compiler-generated frame inside it.
Arguments are raw physical root addresses, not encoded TTBR values. Nothing is
validated by the function. Numeric addresses and generic verified-table handles
are not activation authority.

The proposed exact unsafe-keyword ceiling for `arch/aarch64/transition.rs` is
**1** (the extern block). The assembly macro is a separate trusted assembly
boundary despite not adding an unsafe keyword. Parent integration adds its own
unsafe call/address sites and must obtain policy approval separately. This file
does not change `unsafe_budget.toml`; the aggregate policy gate is not claimed.

Exports in the linked `.text.aluminos_transition` subsection:

| Symbol | Meaning |
| --- | --- |
| `__aluminos_switch_roots` | High callable C-ABI entry |
| `__aluminos_transition_start` | First byte, 4096-byte aligned |
| `__aluminos_transition_end` | Exclusive page-aligned end |
| `__aluminos_transition_low_entry` | Address-only internal entry, not a C function |
| `__aluminos_transition_vectors` | 2048-byte-aligned 16-slot fatal vector table |

For page-aligned low base B, map the whole `[start,end)` extent RX at B, with
exactly the same physical pages and compatible Normal cache/shareability
attributes as the linked high text. Compute the last two arguments as
`B + (low_entry - start)` and `B + (vectors - start)` using checked arithmetic.
Parent policy selects B=`0x20000000`; the assembly does not embed that policy.
No bytes are copied or modified. Current extent is one page, entry offset
`0x3c`, vectors offset `0x800`; integration must derive symbols, not hardcode
these observations. Existing linker `.text.*` collection supplies RX image
ownership. Parent must confirm actual final ELF retention/alignment/permissions.

## Preconditions: all are caller obligations

1. One-shot bootstrap on the sole running PE at AArch64 EL1 in the ordinary
   EL1&0 stage-1 translation regime, MMU and instruction/data caches enabled.
   No concurrent CPU, DMA or firmware table modification, context switch,
   instrumentation, debugger single-step, or asynchronous control reconfiguration.
   Higher exception levels must not trap or redirect these operations in a way
   that violates the contract. Any stage-2 mapping/VMID remains stable and maps
   the supplied addresses to the intended storage. This is not an SMP rendezvous.
2. TCR_EL1: T0SZ=T1SZ=16, TG0=00 and TG1=10 (4 KiB), EPD0=EPD1=0,
   IRGN0/1=ORGN0/1=01 (WBWA), SH0/1=11 (Inner Shareable), A1=0, AS=0,
   TBI0/1=0, DS=0, HA=HD=0, HPD0/1=0, E0PD0/1=0. IPS must be a supported
   implemented width no greater than 48 bits. Baseline 64-bit descriptors,
   four levels starting at L0; reject enabled LPA2/D128, permission indirection,
   permission overlays, tagging, or other extensions changing these semantics.
   Where implemented, TCR2 and other extension controls must be checked too.
   Unsupported/reserved settings are rejected, not silently masked.
3. Both incoming TTBR ASIDs are zero and CnP is clear. All supplied roots encode
   ASID=0/CnP=0 by being plain aligned PAs within IPS (no high ASID bits, flags,
   truncation or virtual pointers). No ASID/VMID changes occur during transition.
   Relevant SCTLR controls must permit the intended supervisor RX/RW accesses;
   use baseline translation/permission semantics, no BTI enforcement on these
   branch targets, no enabled NMI/superpriority mechanism bypassing DAIF, and no
   pointer-authenticated return requirement for this plain C-ABI leaf. Preserve
   supported TCR, SCTLR and MAIR unchanged; the routine does not repair them.
4. MAIR meanings used by all surviving and temporary aliases are validated and
   unchanged: Normal WB cacheable image/table RAM and Device-nGnRnE UART.
   Memory attributes and shareability of simultaneously reachable aliases agree.
   The inherited mappings of surviving physical pages must already be compatible
   with the replacement mappings. No writable alias of executable/read-only
   image pages is admitted, including HHDM and temporary aliases.
5. Every root and child is an actual 4-KiB-aligned allocated owned page, with
   trusted full-span image VA-to-PA identity and supported PA width, not a caller
   assertion pairing arbitrary memory with a number. The distinct empty page
   has all 512 descriptors zero and stays immutable. Never substitute literal
   zero for an owned empty root. All trees are fully constructed and verified
   before entry; all new leaves are 4 KiB, valid leaves have AF set. CPU writes
   and table walks use coherent Inner Shareable Normal memory. The initial
   DSB publishes prior stores; it does not clean incoherent caches or prove PA
   identity. No table is modified while reachable. Preserve backing permanently;
   the module neither allocates nor reclaims it.
6. Parent supplies final table storage and a separate eight-page temporary arena
   containing the temporary tree and empty root. These are disjoint from final
   tree pages, inherited active tables, stack and executable pages. Temporary
   storage remains reserved after return, but no final table may reach it as a
   child/root. The temporary low tree maps the entire linked transition extent,
   including all vectors, supervisor RX with no writable physical aliases.
7. Inherited and final upper trees map this linked subsection at the same high
   VA to the same image PA, RX. Final upper mappings also retain the caller/LR,
   the entire live stack at unchanged VA/PA with writable permissions, and all
   live data/references (including boot and firmware storage). SP is 16-byte
   aligned. No inherited lower pointer may be used after return unless present
   in final TTBR0. Parent's final TTBR0 policy is only UART at `0x10000000`;
   temporary code/vector aliases must be absent.
8. Incoming exception resources remain valid until the initial high VBAR write
   synchronizes. After that, any exception routed to EL1 is fatal: the selected
   vector masks DAIF and spins locally, without stack/memory accesses or return.
   These are fault containment vectors, not recovery/reporting or negative-test
   success handlers. Hardware errors or higher-EL failures outside this model
   are not recoverable. DAIF stays masked on successful return. VBAR stays on
   owned high vectors, never restored to inherited storage. Before unmasking,
   parent must install and synchronize an appropriate permanent handler policy.

## State and ordering proof to review

| Execution | VBAR | Root action |
| --- | --- | --- |
| Inherited high text | Owned high vectors | Mask DAIF; precompute high return/vector addresses in x6/x7 |
| High text | High | Publish; TTBR0=empty; ISB; VMALLE1IS; DSB ISH; ISB |
| High text then branch x4 to low alias | High | Publish; TTBR0=temporary; ISB |
| Low text | Set low vectors; ISB | Publish; TTBR1=empty; ISB; VMALLE1IS; DSB ISH; ISB |
| Low text | Low, then set high; ISB | Publish; TTBR1=final upper; ISB; branch x6 high |
| Final high text | High | Publish; TTBR0=empty; ISB; VMALLE1IS; DSB ISH; ISB |
| Final high text | High | Publish; TTBR0=final lower; ISB; RET to unchanged LR |

Every “Publish” is conservative `DSB ISH`, not ISHST. The empty root selects
invalid descriptors; ISB makes that selection effective before invalidation.
`TLBI VMALLE1IS` covers global and non-global stage-1 entries for all ASIDs of
the current VMID throughout the Inner Shareable domain. Completion precedes
each make. Each new root is followed by ISB before relying on its translations.
Neither root replacement is a valid-to-valid shortcut. The active fetch/vector
half is always the other half when a root is broken. The all-entry invalidation
also evicts that active half, whose unchanged valid tree can refill normally.

x0..x5 retain arguments; only x6/x7 are additional GPR scratch. x18, all
callee-saved GPR/SIMD registers, x30/LR and SP are untouched. There are no loads,
stores, calls, literal/GOT references or stack operations in the whole function,
not merely during the upper break. Both ADRs execute high before any break and
resolve within the same linked subsection. While low, all branch destinations
come from arguments or saved registers; vectors branch within their own slot.
The compiler sees an ordinary external call with memory side effects, not a
`nomem` inline-assembly block. No compiler-generated body exists while broken.

## Architectural sources

- [Arm memory management guide, 101811_0105_00, sections 8.1–8.3](https://documentation-service.arm.com/static/68e680a2587fd957f5efd742?token=):
  BBM, publication/completion barriers and invalidation scope. Section 8.3's
  optional TLBI domains do not replace the ordinary IS operation used here.
- [Arm A64 ISA, DDI 0602, ID032025](https://documentation-service.arm.com/static/67e40f3398aa3c3b6eea6a85):
  MSR (immediate), DSB, ISB, TLBI, ADR, BR, B and RET instruction definitions.
- [Arm AArch64 system registers, 2021-09-30](https://documentation-service.arm.com/static/6166bfbaac265639eac59049):
  TTBR0_EL1/TTBR1_EL1 BADDR, ASID and CnP fields; VBAR_EL1 bits [10:0]
  RES0 and canonical vector base requirements (VBAR entry, page 2436).
  VMALLE1IS, page 2130, explicitly covers both global and all-ASID non-global
  entries and all walk levels; the non-nXS operation waits for all in-scope
  old-translation memory accesses before completion. These entries and the ISA
  DSB/ISB/MSR-immediate definitions were read from Arm's PDFs on spark-3.
- [Arm Cortex-A72 TRM, section 4.2.6](https://documentation-service.arm.com/static/5e7b6c287158f500bd5bfb61):
  VMALLE1IS is the all-stage-1/current-VMID Inner Shareable operation. This is
  an architectural-operation reference, not an assertion about the runner CPU.
- [Linux proc.S at 7acf90f](https://linux.googlesource.com/linux/kernel/git/torvalds/linux/+/7acf90feab8b009fde7def08ff2c622d0f10e99f/arch/arm64/mm/proc.S),
  `__idmap_cpu_set_reserved_ttbr1` / `idmap_cpu_replace_ttbr1`: source comparison
  for empty-root/ISB/invalidate/completion/make while executing through TTBR0.
  Linux's local TLBI/NSH choice is not copied or treated as normative here.

The guide's descriptor-BBM example alone is not a complete root-switch proof:
the review must also check TTBR context synchronization, supported control state,
the absence of concurrent refill through old roots, and fetch/vector continuity.

## Parent acceptance gates

After final retirement, read actual TTBR0_EL1 and TTBR1_EL1 plus TCR/SCTLR/MAIR,
VBAR and DAIF. Compare actual roots to expected identities, then walk starting
from those actual roots, accepting only allocated final-arena pages. Expected
root arguments or cached handles do not satisfy this gate. Prove coverage both
ways, permissions/cache attributes, no temporary VAs or temporary table children.
Exercise stack/calls, firmware references and UART; run controlled permission
and retired-VA negative guests with reporting handlers. Inspect the final
integrated ELF/disassembly again. An isolated assembly check is not QEMU or
aggregate acceptance. Independent assembly review is still the next gate.

## Isolated spark-3 evidence (2026-10-26)

Artifacts are in `spark-3:/tmp/aluminos-arm-transition-review/`: `harness.rs`,
`transition.rs`, copied repository `linker.ld`, `transition.o`, `transition.elf`,
`disassembly.txt`, `layout.txt`, `validate.py`, `mutant.o`, `mutant.elf`, `red.txt`.
No local/spark-1 compilation, disassembly or tests; no QEMU runs. The harness
only declares `#![no_std]` and `pub mod transition;`, without activation.

Commands on spark-3:

```sh
~/.cargo/bin/rustc +nightly-2026-10-26 --edition=2024 --crate-type=lib \
  --target=aarch64-unknown-none -C opt-level=2 --emit=obj \
  -o transition.o harness.rs
ld.lld -T linker.ld -e __aluminos_switch_roots transition.o -o transition.elf
llvm-objdump -d --no-show-raw-insn transition.elf
llvm-readelf -s -S -r transition.elf
python3 validate.py transition.elf
```

Compiler: `rustc 1.101.0-nightly (76456a688 2026-10-25)`. Observed one 4096-byte
AX text section, 156-byte routine, entry/vector offsets `0x3c`/`0x800`, and no
remaining relocations. The remote checker compares the complete emitted body
(including ADR targets), all three break/make sequences, all vector slots and
their self-branches, extent/alignment and relocation absence. A separately
compiled mutation deleting the first TLBI failed the instruction-sequence
assertion (red); the intended ELF passed (green). This checks the emitted
contract, not the architectural correctness of that contract or a real guest.

SHA-256:

```text
transition.rs   9c3b2567f3afaf444f6f606e33220450ffca7075f7e90e4bc1aff8c4ee781452
transition.elf  15b8503bb7a6393c5ca0306a168f55a4e04a96b614ddac4c76e17e3aede12529
```
