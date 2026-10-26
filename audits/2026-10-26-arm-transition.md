# AArch64 root-transition independent review — 2026-10-26

Verdict: **approve the exact isolated assembly conditional on every stated caller precondition. No assembly blocker found. Approve an exact unsafe-keyword ceiling of 1 for `arch/aarch64/transition.rs`. No activation or full takeover acceptance.**

Scope: `arch/aarch64/transition.rs` and `arch/aarch64/TRANSITION.md`, against ADR-0006 and the memory-design/foundation reviews. This is the finite M0 bootstrap-boundary repair within the single-address-space, dual-architecture native OS direction. It does not accept M1, alter expiry gates, authorize ledger deletions, or approve the parent's unfinished integration. Only this audit was written. No agents, builds, tests, disassembly generation or guests were started. Saved Spark-3 evidence was inspected; no workload execution occurred locally or on spark-1.

## Instruction-level result

### Both halves use strict break-before-make

`transition.rs:58–67`, `75–83` and `91–99` perform three separate replacements: inherited lower to temporary lower, inherited upper to final upper, and temporary lower to final lower. Each selects the real all-invalid root, executes ISB, invalidates with `VMALLE1IS`, waits with `DSB ISH`, synchronizes, and only then selects the new root followed by ISB. There is no direct valid-root-to-valid-root shortcut.

The reasoning depends on the immutable empty page and sole-PE/stable-regime contract (`TRANSITION.md:46–84`). Publishing the empty and new trees precedes their selection. The ISB after the break makes subsequent walks use the empty root; old cached translations and in-flight walks are covered by the invalidation/completion sequence before make. An unchanged opposite-half tree can refill after the all-entry invalidation. No other PE may keep walking a replaced root. This is not an SMP switching protocol.

[Arm's memory-management guide §8.1](https://documentation-service.arm.com/static/68e680a2587fd957f5efd742?token=) supplies the invalid/publication/invalidation/completion/make rule and explains why invalid translations do not need a second invalidation on make. §8.3 describes optional TLBI domains; this routine uses ordinary Inner Shareable maintenance. The root-switch conclusion additionally depends on TTBR context synchronization and the explicit execution-state proof below; a descriptor-update example alone does not prove it.

The [Arm system-register reference](https://documentation-service.arm.com/static/6166bfbaac265639eac59049), VMALLE1IS entry, printed page 2130, explicitly includes all walk levels, globals and non-globals of every ASID in the applicable current-VMID regime. Its ordinary, non-nXS completion covers old-translation accesses. This addresses inherited global entries as well as the temporary aliases; an ASID-only invalidation would not establish the same result.

### Publication and synchronization

The first `DSB ISH` at line 58 publishes caller table stores under the coherent Inner Shareable memory contract. Subsequent barriers are conservative full read/write ISH barriers, not store-only completion barriers. `DSB ISH` follows every TLBI; every TTBR write and every VBAR change has a following ISB before the code relies on it. No MAIR/TCR reinterpretation is attempted during replacement.

The [Arm A64 ISA reference, DDI 0602 ID032025](https://documentation-service.arm.com/static/67e40f3398aa3c3b6eea6a85), DSB pages 396–398, ISB page 434 and MSR-immediate pages 656 onward, supports those barrier and DAIF semantics. The absence of cache-clean instructions is acceptable for the stated coherent table storage and unchanged image bytes. These barriers cannot establish physical identity or repair incompatible aliases. An external call without a `nomem` claim also does not invite compiler movement of table stores across a falsely pure assembly boundary.

### Fetch and vector reachability in every window

- Entry through line 55: inherited high code executes; incoming exception resources remain valid until the new high VBAR synchronizes. Both ADRs run high and save high continuation/vector addresses before any break.
- Lines 58–68: upper code and upper vectors survive the initial lower break. After installing temporary TTBR0, `br x4` enters its exact low alias. High vectors are still valid during that branch.
- Lines 72–80: low VBAR synchronizes before TTBR1 is broken. All instruction fetches and EL1 vector entries then use the temporary lower tree. Eviction by VMALLE1IS can refill that tree. The high SP and LR remain register values, never dereferenced.
- Lines 81–87: final upper translation becomes effective before restoring high VBAR. While that VBAR change synchronizes, either low or high vectors are reachable. Only then does `br x6` return to high execution.
- Lines 91–100: final upper code and vectors survive lower retirement and final lower installation. RET occurs after final TTBR0 synchronization and uses the unchanged high LR.

All 16 vector slots at lines 105–113 mask DAIF and branch to their own local spin instruction. There are no stack accesses, external branches, calls, WFE/WFI dependencies or attempted exception returns. They work at either alias, including current-EL SP0/SPx vector offsets. They are fatal containment only, not diagnostic or recoverable handlers. DAIF remains masked and VBAR remains owned high on successful return, as documented. NMI/superpriority bypasses, debugger interference and conflicting higher-EL routing are excluded by the contract; masking alone is not being used as a proof that exceptions cannot happen.

### ABI, linked layout and references

The full body, lines 51–100, writes only x6/x7 besides architectural control state; x0–x5 retain arguments. x18, x19–x29, x30/LR, SP and SIMD registers are untouched. BR does not overwrite LR; RET uses x30. There is no compiler frame inside this global-assembly function and no load, store, literal pool, GOT access or call. In particular, lines 76–83 contain no high-address access while upper translation is unavailable. Saved high addresses in registers do not themselves access high memory.

The section starts and ends on 4096-byte boundaries, with a 2048-byte-aligned vector table (`transition.rs:44–49`, `105–116`). The inspected linked body is 156 bytes and the whole extent is one page. The two ADRs resolve within that section. Mapping the entire extent at page-aligned B preserves vector alignment; checked symbol-offset alias derivation is required by `TRANSITION.md:34–42`. Exact PA identity, RX permissions and compatible physical aliases remain caller proofs. The production linker collects `.text.*`, but its isolated harness does not prove final integrated retention, permissions or runtime relocation identity.

### Supported configuration and unsafe boundary

`TRANSITION.md:53–68` fixes two 48-bit VA halves, 4-KiB granules, L0 roots, supported PA width at most 48 bits, enabled walks, WBWA/Inner Shareable walks, A1=0, AS=0, both incoming ASIDs zero and CnP clear. It rejects extensions that change the reviewed descriptor/permission semantics. Consequently plain aligned root addresses encode the intended TTBR fields without silently switching ASIDs. Relevant SCTLR/MAIR and higher-EL state must really satisfy the contract, including table byte interpretation, permissions, ordinary branch/return semantics and stable stage 2 when present. Broad contract language is not an implementation of those checks.

The unsafe extern block at `transition.rs:5` is the sole unsafe keyword site. Its six numeric arguments confer no safe activation authority, and its safety documentation points to the complete contract. Approve **1**, confined to this file and exact assembly. The trusted `global_asm!` body still requires review despite not incrementing that count. This approval neither changes `unsafe_budget.toml` nor covers additional call/address/storage sites or resolves BOOT-UNSAFE.

## Saved evidence inspected

Read `spark-3:/tmp/aluminos-arm-transition-review/{harness.rs,disassembly.txt,layout.txt,validate.py,red.txt}` and the saved source/ELF hashes. The current source hash matches the saved source. The disassembly shows the complete reviewed sequence, high ADR targets, and all 16 local vector loops. The layout records AX text alignment 4096, start `ffffffff80000000`, low entry `+0x3c`, vectors `+0x800`, end `+0x1000`, and no remaining relocations.

```text
transition.rs   9c3b2567f3afaf444f6f606e33220450ffca7075f7e90e4bc1aff8c4ee781452
transition.elf  15b8503bb7a6393c5ca0306a168f55a4e04a96b614ddac4c76e17e3aede12529
```

`validate.py` checks the emitted sequence, ADR targets, aliases, slots and layout; `red.txt` records the mutation's sequence assertion failure. The documented green run was not rerun. These checks corroborate emission and catch mutation; matching a prescribed instruction list is not independent architectural proof. No guest behavior follows from them.

The large Arm instruction/register PDFs could not be fetched through the web tool (size/timeout); their saved Spark-3 text was read directly for the cited entries. The guide was read directly online. Independently inspected the pinned [Linux proc.S](https://linux.googlesource.com/linux/kernel/git/torvalds/linux/+/7acf90feab8b009fde7def08ff2c622d0f10e99f/arch/arm64/mm/proc.S) reserved-TTBR1 helper and `idmap_cpu_replace_ttbr1`: it likewise separates roots through an empty tree while executing from TTBR0. That is corroborating implementation comparison, not architectural authority; its local TLBI/NSH policy is not imported here.

## Integration blockers, not defects in this assembly

No finite assembly fix is requested. The following remain blocking before activation acceptance, with bounded completion work already specified by the contract:

1. **Authentic resources and manifest** — `TRANSITION.md:75–97`: implement trusted full-span VA/PA identity, one-shot permanent ownership, disjoint empty/temporary/final storage, immutable verified trees, exact executable aliases, compatible physical attributes/W^X, and retention of the entire live stack/LR/data/firmware graph. Arbitrary `(slice, PA)` pairs or generic verified handles are insufficient.
2. **Executable configuration predicate** — `TRANSITION.md:46–74`: read and reject unsupported actual controls before entry; validate relevant implemented extensions rather than merely asserting the prose contract. Do not let an unsupported boot configuration reach this unchecked leaf.
3. **Integrated evidence after final retirement** — `TRANSITION.md:163–172`: inspect the final ELF, then read actual TTBR0/1 and controls, compare identities and walk from those hardware-read roots through allocated final storage. Prove exact manifest coverage, effective permissions/attributes, and absence of temporary VAs and temporary table children. Exercise stack/calls, retained firmware and UART; use reporting exception handlers for controlled negative guests. A fatal spin/timeout is not a negative-test pass.

Those omissions are expected parent work, explicitly outside this isolated approval. Complete them on the approved Spark runners and obtain the takeover review before claiming activation, ADR-0006 completion, or any M1/ledger acceptance.
