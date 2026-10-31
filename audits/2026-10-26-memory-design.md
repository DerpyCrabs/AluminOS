# ADR-0006 design review — 2026-10-26

Verdict: **approve the direction for bounded implementation, with the conditions below; do not accept the owned-memory implementation yet.** A shared heap-free builder with two architecture encoders, owned static backing, 4 KiB leaves and physical-alias W^X is an appropriate prerequisite to the dual-architecture native desktop. No allocator, scheduler, driver framework or runtime mapping API is needed for this change. ADR-0006 should retain PROPOSED status until its transition contract and ownership boundary are recorded and independently reviewed. The future assembly need not exist before builder implementation starts.

Scope: source/design inspection only; no builds, tests or guest runs performed by this reviewer. M0 acceptance at commit `335b9d5` is acknowledged, not re-audited. The final bootstrap audit and its evidence were not duplicated. Subsequent typed-address groundwork in `kernel/memory/src/lib.rs` was inspected; the parent's Spark-3 test/compile results are reported evidence, not independently rerun here. That crate has no runtime consumer and does not constitute takeover. Only this audit file was written.

## Correctness conditions

### 1. Specify the full retained mapping set and the takeover call boundary

ADR lines 18–24 name inputs but leave their reconciliation unspecified. `kernel/src/main.rs:44–98` holds Limine response references, initializes ACPI, then creates the console; its current stack is inherited. `STACK` requests a size, not a Rust-owned stack extent. Both linker scripts align section starts but export no section-boundary symbols (`arch/*/linker.ld:5–12`).

Before integration, define a bounded manifest of half-open page ranges with explicit reasons and permissions:

- Export start/end boundaries for requests, text, rodata, data/BSS and image extent, including linker padding/orphans. Reject a page that would require incompatible section permissions. Validate image-offset arithmetic and physical bounds for the whole arena, not just its first page.
- Choose the stack policy explicitly. The minimal returning takeover preserves the current stack virtual addresses and every live frame, retaining validated bootloader RAM coverage. Alternatively switch to an owned stack through a nonreturning continuation; moving SP inside an ordinary returning Rust function is not sufficient. Do not infer the full live extent from a late SP value plus the requested stack size.
- Copy boot metadata into bounded owned storage or preserve all response/pointer-array storage still referenced. Retaining bootloader-reclaimable RAM is allowed; retaining its old tables as inactive RAM is not the same as using inherited roots.
- Apply page classification before mapping: Usable RAM, image, retained bootloader and ACPI RAM are separate policies. Omit unused framebuffer/modules rather than guessing attributes. Ordinary Reserved/Bad and physical holes are never generic RAM. MappedReserved used for ACPI must remain explicitly classified. Reject ambiguous partial-page boundaries unless the whole covered page is established compatible; unchecked outward rounding can map a hole or MMIO.
- Validate virtual canonicality, physical width, overflow, overlaps and kernel/HHDM/device-window collisions. Equal duplicate requests may be coalesced; incompatible ones fail before publishing any table.

A broad all-RAM HHDM is optional, not an allocator prerequisite. If retained, split image aliases so text has no writable alias, rodata has no writable alias, and all aliases have compatible attributes. The stronger policy is physical W^X across *every* mapping, including transition mappings; checking only text's primary VA is insufficient.

### 2. Ownership must include firmware, tables and UART

`firmware/acpi/src/lib.rs:56–60` stores static table slices; lines 213–214 retain the HHDM offset and region slice. `init_with_regions` (lines 274–286) requires permanent immutable mappings. `firmware/acpi/bridge.c:14–15,29–33` retains static metadata and makes unmap a no-op. Replacing those virtual addresses after discovery invalidates the existing interface even if the physical pages survive.

Minimal integration: discover ACPI before takeover, preserve its validated HHDM addresses and reserve its backing pages permanently in the boot owner. Keep the C metadata and region storage alive too. Expose firmware borrows tied to a permanently retained owner, or explicitly justify the permanent one-shot owner behind the existing static contract. Copying only MADT/MCFG/FADT summaries does not relocate uACPI's retained pointer graph. No reinitialization or reclamation is needed.

`SerialMmioPage` is deliberately a validated descriptor, not ownership (`firmware/acpi/src/lib.rs:170–175`); validation can be repeated. Consume a unique UART claim into a mapped register handle, retaining it with the active address space. On ARM, keep the existing console VA or construct its final handle after takeover; do not leave a pointer into a removed TTBR0 window. x86's current UART is port I/O and needs an exclusive port claim, not a fabricated MMIO page. Do not call `board::console` again merely to reconstruct a handle: its ARM path currently installs its own tables.

The table arena needs single acquisition, stable physical backing and no safe mutable access after verification/activation. A non-Clone wrapper alone does not prevent a second constructor, duplicate raw aliases or dropping backing while hardware still walks it. An active owner is permanently retained; dropping a handle must not free/reset the arena. Hardware-accessed table storage needs an explicit trusted access contract, including accessed/dirty updates; do not expose ordinary immutable Rust references while hardware can modify entries.

**BOOT-STATIC is not resolved by wrapping only the table arena.** Firmware metadata/regions and exclusive UART ownership need evidence too.

### 3. ARM transition is plausible; exact sequence is an implementation-review gate

`arch/aarch64/mod.rs:32–75` currently replaces TTBR0 only and leaves high-half execution inherited. It is a useful device-attribute example, not a safe template for TTBR1 replacement. ADR lines 27–31 need a named transition state machine and resource set.

Required states: inherited high half → owned temporary lower-half environment → invalidated/broken old upper half → final upper half → final lower half. Review both root replacements, including the initial installation and eventual removal of the temporary TTBR0 tree. Merely switching to a different root does not document break-before-make or stale-translation removal.

Before accepting activation code, require:

- Validated EL1, two 48-bit halves, 4 KiB granules, implemented PA width, table-walk/cache/shareability configuration and relevant TCR/SCTLR/MAIR/ASID settings. Reject unsupported descriptor extensions/geometry instead of masking address bits. Preserve only explicitly supported settings, not arbitrary inherited state.
- An independently reviewed, instruction-level sequence identifying the break mechanism, publication/completion barriers, ISBs and TLB invalidation coverage, including global translations. Use a real owned empty root if the chosen mechanism needs one; writing TTBR=0 is not intrinsically an invalid address space.
- A self-contained lower-half trampoline with a known executable page, stack if used, literals and transition arguments. No compiler-generated high-half call, spill, panic, return, GOT access or instrumentation is permitted while TTBR1 is unavailable. Prefer a dedicated image text section mapped at a low alias, avoiding copied-code cache maintenance; any copied-code alternative must specify instruction-cache synchronization.
- A defined exception policy: mask asynchronous sources and provide a usable minimal vector/fatal path for the transition, or justify the supported failure model explicitly. Masking IRQs alone does not prevent synchronous exceptions. No high-half VBAR target may be relied on while that half is broken.
- Return to final high-half execution before retiring temporary lower mappings, invalidate their cached translations, and verify both final TTBRs. Final TTBR0 can contain only the UART mapping (or an owned empty tree if unused). Temporary storage may remain reserved but must be unreachable as translation structure and absent as temporary VA mappings.

This is not a demand to prove unwritten assembly now. The above is the finite checklist for the activation implementation review. QEMU success alone is not a substitute for reviewing architectural ordering.

### 4. x86 needs an explicit supported-state policy

ADR lines 26–27 are directionally correct but “validated” needs a concrete predicate. Require LA57=0, the expected long-mode/PAE state, CPU NX and PAT support, EFER.NXE and CR0.WP enabled, supported physical-address width and legal CR3 fields. The minimal policy is PCIDE=0 and PGE=0, reject otherwise, final entries non-global, and a normal flushing CR3 load. This avoids adding general PCID/global invalidation machinery. Do not accept nonzero PCID/PGE states without implementing and reviewing their full invalidation path.

Validate the PAT entries actually used and preserve their meanings; do not rewrite PAT with live incompatible mappings. Account for effective memory type, including inherited MTRR constraints, before claiming WB/uncached device semantics. The current x86 UART exercises no MMIO encoder, so host encoder tests must still cover that path.

Keep the instruction stream, live stack, referenced data, table-access mapping and any retained descriptor/exception resources valid across CR3 replacement. Set effective supervisor RO/NX permissions through the entire hierarchy, not leaf flags alone. An independent active-table walk cannot prove stale TLB state was flushed: inspect the activation sequence and test permission removal as well.

### 5. Make the verification sentence precise

ADR line 40 should mean **every reachable table page is owned arena storage; every leaf matches the manifest**, not that mapped RAM and MMIO themselves live in the arena. Start inspection from hardware-read CR3 / both TTBRs after final retirement, with independently read control/attribute registers. Validate a child table address against allocated arena pages before dereferencing it. Bound traversal, detect cycles/illegal reuse, reject huge/block/reserved descriptors and non-arena children. Compare coverage in both directions: no extra leaves and no missing requested pages. Decode effective ancestor permissions and memory attributes, and allow only documented hardware-mutated bits (e.g. accessed/dirty), not arbitrary differences.

Use an allocated-table bitmap or equivalent bounded metadata. “Inside arena” alone admits an unallocated zeroed page. Root and child levels must be legal. Final reachable tables must exclude temporary roots even when those roots remain reserved in the same arena.

## Minimal common/architecture API boundary

Keep `kernel/memory` no_std and forbid unsafe. Its existing address/range types represent numbers, not authority; canonicality and hardware width remain checked by the selected geometry. No DMA constructor or implicit physical/virtual conversion is needed.

The following is a proposed contract, not a request for a general VM framework:

| Common builder owns | Architecture/trusted boot layer owns |
| --- | --- |
| `Mapping { virt: VirtRange, phys: PhysRange, perms: ReadOnly / ReadWrite / ReadExecute, kind: NormalRam / Device }`; equal lengths; bounded manifest and physical-alias validation | Validated immutable `BootCaps`, image VA↔PA conversion restricted to the image, hardware register inspection |
| Four-level, 512-entry, 4 KiB tree topology; ARM chooses lower/upper root, x86 one root through geometry supplied by backend | Production `encode_table(level, PhysAddr)` / `encode_leaf(PhysAddr, perms, kind)` and strict `decode(level, raw) -> Invalid / Table / Leaf / Error`; masks and attribute slots remain here |
| Bounded allocation using `TableId`; indexed reads/writes through an exclusive safe store interface; capacity errors poison/discard the inactive build | One-shot arena acquisition, aligned storage, checked TableId↔PA mapping and narrowly unsafe memory access |
| `build(...) -> InactiveTables`; full manifest validation; `verify(inactive) -> VerifiedTables`, consuming the mutable build authority | `activate(VerifiedTables, TransitionResources)` consumes verified state; publication, root writes, barriers, TLB maintenance and final register readback |
| Bounded whole-tree inspection and semantic manifest comparison using strict backend decoding | Safe bounded access to owned hardware table storage; frozen control-state snapshot and effective architecture attributes |
| Retained claims and active-owner lifetime; no safe mutation/reclamation API | MMIO pointer/port handle construction from an active unique resource claim; ACPI FFI bridge |

The trusted store must guarantee that its reported PA identifies the exact retained page it writes. Do not let generic callers provide arbitrary `(mutable slice, physical_base)` pairs and activate them through a safe API. Generic encoder/store traits may be internal/sealed; an arbitrary safe implementation must not manufacture trusted verified hardware tables. Use one topology algorithm and real production encoders in host tests, not two separate architecture builders plus a superficial common facade. `Device` maps to ARM Device-nGnRnE and an explicitly validated x86 uncached policy; omit optional WC/framebuffer support now.

## Finite experiments and acceptance evidence

Use spark-1, spark-2 or spark-3 for isolated builds and guest execution; preserve
existing personal services. ARM guests use KVM and x86 guests use TCG on these hosts.

1. **Host boundaries with both production encoders:** canonical-hole crossings, highest supported PA, alignment/overflow, zero lengths, overlapping VA, physical RW/RX aliases, conflicting attributes, compatible aliases, 2 MiB/1 GiB/512 GiB tree boundaries, both ARM halves, exact-fit arena and one-page-short arena. Require exhaustion before activation with no published partial state. Negative decode cases include blocks/huge pages, reserved bits, wrong levels, cycles, out-of-arena and unallocated children. Supplement encode/decode round trips with fixed expected-bit fixtures so one shared encoding bug cannot self-confirm.
2. **Register and relocation experiment:** record actual boot control state on both supported runners, image/HHDM placement, live stack coverage and firmware ranges. Unsupported state must produce a bounded failure. Derive arena sizing from the chosen manifest; approximately one leaf-table page per populated 2 MiB VA region plus intermediate/root pages, with separate aliases and transition trees counted. Test a normal and a boundary-capacity configuration, not every possible RAM size.
3. **ARM transition experiment:** disassemble the final trampoline and inspect references, then boot it on KVM with final TTBR/control snapshots and a full walk. Verify that transition pages disappear from active translation and execution continues from final high-half code on a valid stack. Review the exact barriers against the selected architecture manual; this review has not certified an instruction sequence.
4. **Both-target positive takeover:** walks from actual roots agree exactly with the manifest; no block/huge leaves, inherited table children, writable executable physical aliases, incompatible cache aliases or temporary mappings. Exercise stack writes and calls, reread/check ACPI table bytes through retained pointers, and perform serial output/drain and existing board exit after takeover. Printing cached table lengths alone is not an ACPI mapping test.
5. **Negative guests:** deliberate capacity/invalid-table rejection before switching, and controlled attempts to write protected text/rodata, execute RW data, and access retired transition VAs. Use a minimal architecture test exception path with a recognizable expected result; timeout/triple fault is failure, not proof of correct protection. No scheduler or general interrupt subsystem is needed. Verify that post-switch checks execute after the final invalidation, not between intermediate roots.
6. **Evidence:** retain exact source/image hashes, compiler/linker and QEMU settings, serial/QMP/exit evidence, root/control dumps and walk counts. Existing bootstrap pass/fail controls remain necessary, but are not sufficient acceptance for owned memory.

The outstanding experiments establish supported control state, practical arena capacity, transition correctness and actual permission enforcement. No performance or desktop claim follows from them.

## Sequencing without moving expiry gates

**Recommended: explicitly record a finite M0 boundary-remediation scope for this takeover.** `ARCHITECTURE.md:38–40` already requires replacement at the M1 boundary before consumers. This recommendation interprets that boundary obligation narrowly; it is not permission to leave the stage at M0 throughout kernel-core implementation.

1. Record the scope before builder/backend implementation: typed addresses, owned manifest/table builder, both encoders, takeover of existing bootstrap mappings, firmware/UART ownership, and tests only. The parent's typed-address crate fits this scope. Keep `current_milestone = "M0"`, all four M1 expiries and the test gate unchanged. M0 acceptance remains the historical result at `335b9d5`, not acceptance of subsequent changes.
2. Implement and validate this remediation using the unchanged aggregate test entry point on the approved runners. No allocator, additional driver, SMP, runtime mapping consumers or component runtime may enter this scope. Do not let the work expand indefinitely under a bootstrap label.
3. Independently review takeover evidence. Delete BOOT-4K only with complete both-target active-tree and activation evidence; delete BOOT-STATIC only if firmware/metadata/UART ownership also meets its removal condition. Do not delete BOOT-ABORT or BOOT-UNSAFE merely because memory takeover passes. This review does not authorize any deletion.
4. Close the boundary-remediation tranche. **Before broader M1 implementation, advance the declared stage.** Any remaining M1-expired entries then make architecture-check and the aggregate test gate red until their actual fixes and independent review. Do not lower the stage or extend expiries to recover green. Do not introduce runtime components on the unresolved abort policy or ordinary native consumers on an unresolved unsafe boundary.

Alternative, if the parent categorizes takeover itself as M1 work: advance to M1 immediately and accept the red aggregate gate. `xtask/src/main.rs:423–429` runs host/policy checks before guest builds; `test` and `host-test` cannot certify this intermediate tree. `build` is a separate action and does not establish policy acceptance. Direct focused host tests and manually run guest images on approved Sparks can provide explicitly partial evidence; retain normal provenance and verdict controls. Do not modify `xtask test` to skip expired hacks, temporarily edit the source snapshot back to M0, or describe manual boot as an aggregate pass. A future diagnostic runner could report both failing policy and guest results, but is not required for this remediation and must still return aggregate failure.

The ledger's phrase “all shortcuts ... block transition to M1” must not silently become “expiry does not matter during M1.” Under the alternative, describe the tree as **M1 work in progress, transition/acceptance blocked**, with the gate still enforcing that fact. Under the recommendation, record that only the already-required bootstrap boundary repair is in progress. Neither choice accepts M1; neither waives any expiry. BOOT-ABORT/BOOT-UNSAFE fixes require their own scoped review, not a forced allocator/scheduler expansion of ADR-0006.

## References and acceptance decision

Local evidence: ADR-0006 lines 11–45; ARCHITECTURE.md and HACKS.md at accepted M0; kernel entry, both architecture modules/linkers, both board console paths, ACPI interface/Rust/C bridge, and the new address-only crate. No historical research sweep was used.

The pinned [Limine protocol](https://raw.githubusercontent.com/Limine-Bootloader/limine-protocol/3a0526b700e356f0eac1b71a77697b3fd1c707a3/PROTOCOL.md) documents response storage, entry state, image translation and cache layout. In particular, revision 6 supports choosing a strict x86 PCIDE/PGE-zero predicate, rather than inventing general PCID support. Architectural implementation review must cite the applicable [Intel system-programming manual](https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html) and [Arm architecture reference manual](https://developer.arm.com/documentation/ddi0487/latest/) sections for its chosen sequence. The Arm documentation page did not expose readable instruction-level material in this review; no exact break-before-make sequence is represented as externally verified here.

**Conditions before design acceptance:** record the retained-map/stack policy, permanent ownership handoff, supported architecture state, minimal API boundary and explicit sequencing interpretation above. **Conditions before implementation acceptance:** review the actual ARM/x86 activation sequences and trusted unsafe boundary, satisfy the finite host/guest evidence set on both targets, and resolve each ledger item separately. Builder/encoder work may proceed now within the recorded remediation scope; final activation correctness remains a blocking implementation-review condition. No M0 re-acceptance, M1 completion or Ladybird readiness is claimed.
