# Owned storage independent source review — 2026-10-26

Verdict: **approve the scoped ownership source changes and exact unsafe ceilings below. No blocking source defect found in this scope.** This is not activation, complete firmware-reservation acceptance, ADR-0006 completion, or permission to remove BOOT-STATIC/BOOT-4K. The aggregate policy gate remains red.

Reviewed ADR-0006, the memory-design and memory-foundation audits, the uncommitted ACPI library/bridge/interface/discovery changes, kernel allowlist replacement, `kernel/src/boot_store.rs`, numeric root/readback additions and their regression tests. Read `kernel/memory/OWNERSHIP-VERIFICATION.md` and the ACPI README evidence. Only this audit was written. No implementation edits, subagents, builds, tests, guests, policy execution, or Spark access were performed. Unrelated architecture transition/cache work present in the shared checkout is outside this verdict.

## Ownership and publication

- `firmware/acpi/src/lib.rs:265` consumes acquisition with an AcqRel swap before validation. Capacity, invalid regions, mapping, parsing and C initialization failures all leave acquisition consumed. Dropping either a failed local owner or successful `Acpi` cannot reset it. Private non-Clone handles and the absence of reset/release methods preserve the single permanent instance.
- `firmware/acpi/src/lib.rs:293` initializes stable context storage before Release publication at line 297. Callbacks load with Acquire at line 305. The acquisition flag alone is not being mistaken for context publication. A callback before publication sees null; after publication it sees the copied immutable context. No subsequent writer or destruction invalidates shared context references. The caller's allowlist is borrowed only while copying; neither it nor caller RSDP/HHDM variable storage is retained.
- `firmware/acpi/src/lib.rs:257,415` supplies the aligned permanent 16 KiB metadata allocation through a raw pointer, without forming a Rust byte reference. C alone mutates that storage. `firmware/acpi/bridge.c:36` no longer maintains a second metadata buffer or RSDP variable. The pinned upstream `tables.c:251` retains the buffer pointer; its inline descriptors/table array/early-access flags and `g_uacpi_rt_ctx` remain permanent C globals covered by the one-bootstrap/no-other-uACPI-users contract. Ownership does not mean those globals vanished or became independent instances. The FADT normalization path at `tables.c:1526` copies into C context before modifying its copy.
- `firmware/acpi/src/lib.rs:58,76` exposes firmware table borrows tied to `&Acpi`, while internal static slices rely on permanently retained immutable backing. The owner owns metadata and context, **not newly allocated firmware pages or HHDM mappings**. The unsafe caller must establish and retain those external reservations. C's mutable pointer types do not grant permission to mutate bytes underlying the Rust firmware slices. No runtime AML/reinitialization path is admitted here.

## Permanent hardware-table backing

`kernel/src/boot_store.rs:15–32` has actual disjoint aligned static backing: 512 final pages and eight transition pages. `Store` fields are private, it is not Clone, and its pointer comes directly from the selected static `UnsafeCell`, not from caller-supplied slices. The private acquisition helper cannot be invoked externally to fabricate another store. The unsafe Sync implementation permits shared access to the acquisition gate and storage container; it does not expose shared Rust references into the hardware entries.

`boot_store.rs:61,77` makes both acquisition entry points unsafe. Their contracts require validated linear image-to-physical identity, live normal WB RAM, permanent retention and exclusive inactive access. Safe numeric inputs alone cannot establish hardware authority. `boot_store.rs:90` consumes each independent acquisition even on validation failure. Lines 95–112 check the entire arena's image coverage, image/base alignment and physical arithmetic overflow; lines 124–145 bound both page IDs and slots. The physical extent check makes subsequent indexed physical addition safe. Architecture-specific physical width remains the encoder/activation boundary's responsibility.

The stored raw pointer survives moving the token because the allocation is static. Dropping a token, an unsuccessful build, or a verified wrapper never frees, zeroes or reacquires backing. Final and transition stores remain independently claimed. No safe mutable access survives consumption into `VerifiedTables`; the wrapper exposes neither store nor encoder. There is currently no kernel runtime consumer of this module, so this review does not attest to an activation caller enforcing that consumption.

`boot_store.rs:130–145` uses aligned volatile u64 reads/writes and never creates entry references. `UnsafeCell` prevents treating hardware-visible contents as immutable Rust storage; volatile reads obtain current descriptor values including hardware A/D updates. Volatile is **not** publication, an inter-CPU synchronization primitive, a TLB invalidation, or a general guarantee for concurrent software writes. Approval is limited to the documented inactive single-bootstrap writer and later hardware-defined A/D updates. The trusted activation layer must supply architecture ordering/cache rules and disallow software writes to reachable tables; decoders must continue to admit only their documented hardware-mutated bits. The store does not implement those activation guarantees itself.

## Numeric inspection and kernel allowlist

`kernel/memory/src/tables.rs:146` returns a checked numeric root PA. `inspect_roots` at line 153 rejects root-count/address mismatches and runs the full existing bounded walker again against current entries and the retained manifest. It does not return the cached verification report as fresh evidence. Generic safe stores can still lie or retain aliases; these methods expose no activation capability. The architecture caller must read actual hardware registers, normalize only architecturally permitted fields, establish trusted backing identity and perform required invalidations. Supplying the expected number is not hardware readback.

`kernel/src/main.rs:45–69` replaces global mutable allowlist scratch with a bounded stack array passed for copying. Overflow/capacity fail closed, and no reference into that array escapes into ACPI. Its later diagnostic use is valid. This change does not validate a whole-page takeover manifest: classification of MappedReserved, immutable firmware pointers, retained RAM/image/stack coverage and preservation of original HHDM addresses remain caller-integration work. Their pending status does not block approval of this source tranche.

The legacy `unsafe init` at `firmware/acpi/src/lib.rs:370` also acquires the permanent owner but has no allowlist; `retained_regions()` explicitly returns None. **Keeping it temporarily does not block this source approval.** It cannot support an unconditional claim that every resulting `Acpi` contains a checked reservation inventory. Complete ownership acceptance must use the checked initializer and prove retention, or separately prove the legacy caller's full unsafe reservation contract. New takeover integration must not interpret None as an empty set or as successful reservation validation. This is an acceptance boundary, not a request to remove the legacy API now.

## Exact unsafe ceilings

Inspected every keyword occurrence using the policy's definition: exclude comments/string/character literals, include declarations, blocks and unsafe attributes. The following ceilings are approved for the reviewed source only; no budget file was edited:

| File | Current ceiling | Reviewed count / approved ceiling |
| --- | ---: | ---: |
| `firmware/acpi/src/lib.rs` | 20 | 22 |
| `firmware/acpi/tests/discovery.rs` | 2 | 6 |
| `kernel/src/boot_store.rs` | absent | 5 |
| `kernel/memory/tests/owned_store.rs` | absent | 4 |
| `kernel/memory/src/tables.rs` | 0 | 0 |
| `kernel/memory/tests/tables.rs` | 0 | 0 |

The store's five sites are the Sync impl, two unsafe acquisition declarations, volatile read and volatile write. ACPI's new context operations and exported callback attribute are within its 22-site total; discovery's six include the extern declaration and direct callback checks. Test allowances are not transferable to production. No approval is given here for architecture activation sites or a broader unsafe reserve. Existing kernel-main ceiling need not rise for the stack allowlist replacement. The reported red policy gate must remain truthful until all relevant separately reviewed entries/integration issues are resolved.

## Evidence and limits

The read evidence reports focused owned-store/table work and both kernel target builds on Spark-3; ACPI ownership red/green tests and both freestanding builds ran on Spark-2. No Spark-1 work is reported or requested. These written results are parent-reported evidence, not independently reproduced or hash-bound run logs in this review.

`kernel/memory/tests/owned_store.rs:5,19` checks each actual static arena's capacity, indexed access, numeric identity/bounds and no reacquisition after drop. Host identities are deliberately fictional physical addresses. It does not exercise the store's first-acquisition ImageRange/overflow failure branches or prove actual machine backing; permanent failure consumption is supported here by source inspection of the unconditional pre-validation swap. That limited test coverage is not a source blocker, and should not be described as a tested hardware identity or failure matrix.

The added tables regression checks out-of-range root index, missing/wrong root lists, a successful fresh walk and detection of post-verification descriptor corruption through the synthetic aliased store. Despite its name, it performs no hardware activation. ACPI's reported 17 subprocess scenarios cover copied allowlist lifetime, invalid/capacity inputs, C exhaustion and second-init rejection after success/failure; the unit test checks metadata alignment/size, stable context addresses and permanent acquisition after drop. These tests support the source contracts without proving caller mapping provenance.

Parent integration review and both-target guest runs remain pending as planned: retain firmware/image/C globals and all live resources, validate real image physical identity, consume owners through reviewed activation, then walk actual CR3/both TTBR roots and test the resulting mappings. No passing checks were rerun. Those remaining acceptance tasks do not convert this bounded source approval into a full-goal acceptance.
