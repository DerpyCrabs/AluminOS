# Owned VM parent integration source review — 2026-10-27

Verdict: **conditional source approval for the first focused x86 guest; no consequential implementation blocker found in the reviewed path.** This is not guest permission/guard acceptance or whole-tree acceptance. Register the exact ceilings below and retain the affected focused rerun after the hardware-bit callback cleanup before closing source integration. No new runtime result is claimed.

Read-only review of ADR0067, the implementation self-audit, the specified architecture/storage/manifest/table/removal sources, Host hooks, Cxx mapping smoke/stack integration and strict parser. `audits/2026-10-27-cxx-runtime.md` remains the accepted finite Cxx baseline, including its retained aggregate failures. Broader concurrently changing libc/runtime/backend behavior is excluded. No builds, tests, VM, ARM work or agents were run; only this audit was written. Counts used the existing source scanner's comment/literal masking function without running its policy scan.

## Ownership, publication and guards

- `arch/x86_64/mapping_owner.rs:37,115,162`: private affine capability consumes genuine Pages into ManuallyDrop, exposes no backing view, and extracts the lease only after every removal chunk succeeds. Dropped handles and failed/partial operations retain backing. Existing raw pointers do not confer continued access after transfer; this is the same unsafe foreign-access exclusion contract as the accepted owner boundary. RO describes the virtual view, not physical immutability of the internal RW/NX HHDM.
- `mapping_owner.rs:85,102,114,123` (under `arch/x86_64/`): checked monotonic reservation includes both guards, independently verifies vacancy before publication, and publishes only payload leaves in at-most-56-page chunks. `arch/x86_64/memory.rs:115` rejects the entire [4 TiB,5 TiB) window for ordinary extensions. No later owned allocation recycles guards or retired VA. The 7168-page ceiling is an admission maximum, not a guarantee against earlier manifest/arena exhaustion.
- `kernel/memory/src/manifest.rs:137,152`: the explicit owned-alias path admits RO/RW NX aliases while retaining cache compatibility and physical W/X rejection; ordinary insertion stays strict. `kernel/memory/src/tables.rs:987` requires exact original membership, Normal backing and NX changes, preserving physical identity. These generic numeric APIs do not create native mapping authority.
- `kernel/memory/src/tables.rs:803,815,828,844` inspects the old tree, exact descriptors and prospective tree before publishing and independently inspects the result afterward. Live inspection permits retained empty ancestors but still checks every reachable slot, unique reachability, exact allocated identities and all leaves (`:432,500,542`). Initial public inspection still rejects empty subtrees (`:414,561`). Table pages and VA are retained finite resources, not reclaimed by returning payload Pages.
- `kernel/src/boot_store.rs:339,348,362` checks the entire replacement list, same-arena addresses, bounds, duplicate destinations and expected descriptors before aligned volatile stores. The x86 callback supplies A/D mask 0x60 at `arch/x86_64/mapping_owner.rs:191`; shared storage no longer owns that x86 policy. Protection retains observed A/D bits; removal writes zero. The generic exact-value precheck remains stricter than the callback's hardware-bit comparison. Under the sole-CPU/no-access-to-affected-view contract, this is acceptable; an unexpected change rejects without releasing backing.
- `arch/x86_64/mapping_owner.rs:172,187,196,205` checks controls/fatal resources, reloads real CR3 even if the replacement callback returns an error, rechecks state, then inspects the actual captured CR3 root before restoring the verified owner. `arch/x86_64/memory.rs:228` retains root/cache/control checks and the production Format constraints, including disabled PGE/PCIDE. There is no no-memory compiler escape on the reload. `kernel/memory/src/tables.rs:160` checks supplied-root identity before walking the owned arena.
- `mapping_owner.rs:137,156,177` invalidates the handle before change and takes the verified wrapper before publication. Post-publication errors do not restore that wrapper or free Pages. Preflight may restore unchanged tables; Runtime still poisons on operation failure (`arch/x86_64/runtime.rs:269,283,296`). Guard-entry errors occur before publication; Host marks any Runtime error poisoned (`kernel/src/acpi_host.rs:623,637,650`). The existing vector guard restores only the captured IRQ state and halts on unexpected controls (`arch/x86_64/runtime.rs:365,390`). No rollback, restart or partial-release success is inferred.

## Parent integration and stack

`kernel/src/acpi_host.rs:615–654` gates the three typed hooks with `test-cxx`, uses existing exclusive Host admission (`:660`) and foreground checks, and propagates failures into Host poison. It adds no numeric protect/unmap authority and no unsafe keyword. This review covers these hooks, not unrelated Host behavior.

`kernel/src/cxx_guest.rs:133–159` transfers initialized two-page backing, checks a byte through RW VA, writes it, reads through RO VA, requests RW again, unmaps, verifies original Pages identity/content, drops it and demands exact physical reuse. The allocator zeroes returned allocations (`kernel/src/frame_owner.rs:193`), so the zero check establishes initialized reuse, not that unmap itself scrubs memory. Only the first payload byte is exercised through VA. RW after RO is checked by page-table readback, not by a subsequent virtual write. This is sufficient positive smoke wiring, not a permission-fault test.

`kernel/src/cxx_guest.rs:195–202,239` supplies an actual 256-page (1 MiB) guarded owned view to the scheduler and TLS stack bounds. The permanent leaked capability retains its backing; the HHDM is not lent as the task stack. Mapping smoke and initial stack mapping run during masked bootstrap setup, before dispatch (`:174,179,258`).

The initial compile-probe frame estimate is superseded for this question by read-only inspection of the parent's saved derivative disassembly on Spark2. **The actual bootstrap request is 1 MiB**, `kernel/src/main.rs:99`; 512 KiB is an obsolete total-stack assumption, not an approved bound. No source sizing fix is needed for the inspected path. The separate Cxx task stack is also 1 MiB, but initial mapping smoke runs on the bootstrap stack.

Saved artifact root: `spark-2:/home/crab/Projects/AluminOS-runs/owned-vm-guest.P0BpY4a2/`. Inspected `kernel.disasm` (SHA-256 `ce6b5cce6c82051f1a41a76834355f1493aa77b135adc605a9a48abcac195342`); independently hashed the supplied `target/xtask/logs/run-1793052156787533502-4045374/cxx-kernel.elf` to `046db72bbe0f69b1d45c05add81b6cad496f792ef882c8dfbc18944e60ba222c`. The parent reports successful derivative compilation and stable production VM source hashes. This review read the saved disassembly and hashed the ELF; it did not rebuild, regenerate the disassembly or run it.

- `kernel_main` at `0xffffffff8003e4b0` reserves 0x438d8 bytes; its ordinary call to Cxx at `0xffffffff80049d53` retains that frame and pushes two stack arguments. It is not a tail call.
- `cxx_guest::run` at `0xffffffff80022f70` reserves 0x17248 bytes. It calls Host protection at `0xffffffff80023282` and `0xffffffff800232ab`; unmap reaches change_owned directly at `0xffffffff80023502` after inlining.
- `BootstrapHost::protect_owned` at `0xffffffff8001b300` reserves 0x88 bytes plus six saved registers and calls change_owned at `0xffffffff8001b4dd`.
- `change_owned` at `0xffffffff80013860` reserves 0x30378 bytes. The three large simultaneously live reservations alone total **0x8ae98 = 568984 bytes = 555.65 KiB**, not 568 KiB. This already exceeds 512 KiB but leaves 479592 bytes within the actual 1 MiB request before smaller frames.
- Both Store and overlay `inspect_tree` implementations (`0xffffffff80006ab0`, `0xffffffff800067c0`) reserve 0x4258 bytes plus six saved registers. They are sequential inspections, not mutually nested. Their walkers (`0xffffffff80015600`, `0xffffffff800150d0`) each reserve 0x58 bytes plus six saved registers; source bounds recursion to four paging levels (`kernel/memory/src/tables.rs:517`). Including return addresses, inspector plus four walkers adds 17616 bytes. The inspect_roots wrapper at `0xffffffff800125e0` adds only three pushes and a return address on this path. The intentions helper uses 0x18 bytes plus six saved registers and runs before walking, not under all four walkers.

Adding the inspected Host wrapper, saved registers, return addresses and outgoing arguments places this normal protection/readback chain at approximately **574 KiB**, leaving roughly **450 KiB** in the actual 1 MiB bootstrap stack. The nested inspector does not consume the remaining allowance or establish a blocker. This is static accounting of the specified normal chain, not a runtime high-water measurement or a complete bound on panic/fault handling, unrelated bootstrap branches, foreign callbacks or future personality-side mapping calls. Preserve the actual 1 MiB request and assess changed linked call chains separately; do not restore or approve a 512 KiB total bootstrap budget.

`scripts/test-cxx.py:25–27` requires exactly one canonical OWNED-VM marker after HTTPS and before CXX completion, with existing completion/failure checks intact. The marker is emitted only after the smoke assertions. It does not encode guard, RO-write, NX or stale-VA fault evidence.

## Exact unsafe ceilings

These are independently counted current keywords after masking comments/literals, including unsafe declarations and tests; no spare capacity is approved.

| File | Observed / approved ceiling | Policy at review |
| --- | ---: | --- |
| arch/x86_64/memory.rs | 16 | 14; update required |
| arch/x86_64/runtime.rs | 19 | 16; update required |
| arch/x86_64/mapping_owner.rs | 8 | missing; register |
| kernel/src/boot_store.rs | 12 | 9; update required |
| kernel/memory/tests/removal.rs | 4 | missing; register |
| kernel/memory/src/manifest.rs | 0 | keep zero |
| kernel/memory/src/tables.rs | 0 | keep zero |
| kernel/src/cxx_guest.rs | 29 | 27; update required |
| kernel/src/acpi_host.rs | 37 | unchanged 37 |

The stale entries are at `unsafe_budget.toml:42,53,105,272`. This is a concrete source-policy integration condition, not justification for a blanket budget increase. Approval of Cxx's two additional unsafe scalar-access blocks does not renew acceptance of concurrent unrelated backend/runtime edits.

## Evidence and acceptance limits

The retained removal log reports two passing tests, and the focused-green record reports 23 tests. Review of `kernel/memory/tests/removal.rs:19` confirms coverage of exact-vs-partial changes, RO with retained RW HHDM, late A/D update handling, capacity rejection, removal, retained ancestor reuse, a no-write callback rejection and alias W/X. These are saved host evidence, not fresh runs or hardware/TLB tests. The child rerun reported as underway in the brief is pending evidence for this review; no success is presumed. The compile-only probe and previous accepted Cxx guest cannot certify the changed integration binary.

First-guest source authorization is limited to this finite x86 path under existing sole-CPU, foreground, no-unwind/no-concurrent-foreign-access contracts. Final runtime acceptance requires the parent to retain the actual changed ELF/source identity and positive smoke/Cxx return evidence. Before claiming permission/guard enforcement, separately retain expected RO-write and lower/upper guard faults, stale unmapped-VA fault, and NX fault evidence. Failure quarantine is source-reviewed here; do not advertise an exercised guest failure path without evidence. No SMP, physical RO isolation, general stack bound, partial POSIX semantics, VA/table reclamation, browser completion, ARM or whole-tree approval follows.

Snapshot identifiers (SHA-256) bind the central reviewed implementation and integration to this read, rather than later shared-checkout changes:

```text
caadbed5ba9fa0ceca5edd8175d86c2f002e6b1a7552a345b9e1979079099b82  arch/x86_64/mapping_owner.rs
43a63a1c27215426c84a416d8612de832e43a87b54f0a9a72ecc128a7d5e7bdd  kernel/src/boot_store.rs
ad208a000dfb244df89b389772e2baf60c580ea82bcd17cd61ef03b331adba0e  kernel/memory/src/tables.rs
78c4d0ff2c934f97631384ed37b72fb50a5f6b0416d86b610be8080960974afd  kernel/src/cxx_guest.rs
1463bff7a36b2f03636a27e9100907a74c2baf6ce3050db04f476f6140b1d18b  kernel/src/acpi_host.rs
5327d4a048d13258979cd6912206e6b74e7208d4f9a83abed5b5c45278e9188a  scripts/test-cxx.py
```
