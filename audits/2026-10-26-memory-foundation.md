# Memory foundation independent review — 2026-10-26

Verdict: **approve the finite preparatory M0 boundary changes. No remaining source blocker found in this scope. This is not owned-memory activation acceptance.** The prior design review remains the full takeover gate. No BOOT-4K/BOOT-STATIC deletion, M1 acceptance, or completion of ADR-0006 follows.

Reviewed ADR-0006, the memory design audit, address/range/manifest and boot-map code, generic builder/preflight/walker, both production encoders and final tests/specifications, register diagnostics, both linkers, ELF/diagnostic checkers, kernel integration, xtask and unsafe budgets. Only this audit was edited. No builds, tests, guest runs, or subagents were started by this reviewer; saved Spark evidence was read and source hashes compared locally.

## Source correctness boundaries

- `kernel/memory/src/lib.rs:67` constructs nonempty aligned half-open ranges with checked addition; address domains remain distinct numeric values, with no DMA producer or ownership implied. `manifest.rs:103` rejects VA overlap, cache disagreement, physical W^X and writable aliases of read-only storage in either insertion order. Compatible RX/RO aliases remain possible.
- `kernel/memory/src/boot.rs:46` requires contiguous nonempty image sections. `boot_manifest` at line 89 rejects overlapping classified input, requires exact image RAM coverage, omits Reserved ranges and splits HHDM aliases at image boundaries. Text/rodata aliases are RO/NX. Classification and symbol provenance are caller obligations; these numeric APIs do not establish firmware ownership, stack extent, UART exclusivity or a trustworthy Limine adapter.
- `kernel/memory/src/tables.rs:211` preflights exact topology, metadata/store capacity and every required table PA for alignment, width and uniqueness before writes. `build` at line 287 consumes the inputs and returns no partial handle after errors. This is not transaction rollback: later store/encoding failures can leave writes in externally aliased backing, as explicitly documented. No active storage is accepted or published by this API.
- `inspect` at line 367 and `Walker::walk` at line 424 inspect every reachable slot; resolve children only against allocated identities; reject cycles, reuse, unreachable allocation, empty non-root trees, wrong levels, and extra/missing leaves. Geometry round trips plus non-overlapping manifest membership and equal leaf counts establish both coverage directions. Effective readability, supervisor access, write/execute permissions, physical address and kind must match. Recursion is bounded by four levels.
- Public safe store/encoder implementations can lie or retain aliases. `InactiveTables`/`VerifiedTables` expose neither backing nor mutation nor activation; numeric root IDs and inspection reports confer no hardware authority. Trusted physical identity, permanent exclusive ownership and access compatible with hardware A/D updates remain separate integration work.
- Both `arch/*/paging.rs` modules forbid unsafe and use the shared topology. Strict decoders reject nonzero absent encodings, unowned bits, wrong levels and block/huge entries. ARM applies hierarchical AP/PXN restrictions, requires AF/shareability/UXN and validated selected MAIR meanings. x86 accumulates ancestor RW/U/S/NX restrictions, admits A and leaf D, rejects CET/LASS and other unsupported controls, and checks selected PAT meanings. Software snapshots are not CPU/register validation; the uniform-WB MTRR assertion and root CR3 cache policy still require trusted proof. The final six encoder tests include fixed bit fixtures, strict-bit rejection and both real formats through build/verify; they are not merely synthetic round trips.
- Architecture-specific code remains under `arch`; generic memory code adds no architecture cfg, POSIX surface, allocator or runtime consumer. Existing direct bootstrap calls remain direct.

## Image coverage and diagnostics

Both linker scripts now define aligned requests/text/rodata/data and image bounds, including terminal padding and BSS. `arch/{aarch64,x86_64}/linker.ld:27` explicitly places `.got` and `.got.*` within data. This fixes the concrete x86 orphan defect observed in the preceding matrix: GOT placement after requests shifted text off-page. The actual-ELF checker rejected it before boot; the check was not bypassed.

`scripts/test-kernel-layout.py:9` reads actual ELF program/section headers and symbols. It requires exactly four contiguous permission-matched LOAD extents equal to the exported mapping spans and checks every allocated section for coverage and compatible permissions. `xtask/src/main.rs:133` runs it before packaging. This establishes the tested ELF layout, not runtime VA-to-PA identity or arena ownership.

`kernel/src/main.rs:41` captures registers before console construction; reporting later uses copied values. ARM `_start` admits EL1 before the single read-only asm block in `arch/aarch64/boot_state.rs:23`. The three x86 sites are CPUID (`arch/x86_64/boot_state.rs:40`), the private known-MSR reader (line 49), and CPL0 control/SP reads (line 62). MSR callers gate EFER/PAT/MTRR reads on their feature bits, bound variable pairs by MTRRCAP and the finite limit, and gate fixed registers on support. No register writes or pointer dereferences are added. SP is explicitly a sample, not an extent; truncated MTRRs cannot establish complete effective cache attributes.

**Approve the exact new unsafe ceilings of one ARM and three x86 sites** (`unsafe_budget.toml:32–33`) for these reviewed diagnostic functions. Existing ceilings are unchanged, and generic memory/encoders retain zero. This approval does not extend to activation or resolve BOOT-UNSAFE.

`scripts/test-boot-state.py` checks evidence presence/order, not supported paging state or complete MTRR interpretation. The final `xtask/src/main.rs:274` invokes it after validating the expected guest verdict and before reporting success, for both positive and deliberate-failure boots. Diagnostic failure propagates through the normal harness.

## Evidence inspected

The parent reports `./scripts/remote.sh test --target all` exited zero. Saved session logs and four guest results corroborate the final matrix:

- ARM: `target/remote-evidence/spark-3/run.JN3upABL/logs/run-1793010301485980748-733511/`; Pass `1793010303191766606`, Fail `1793010309478252307` (suffix `733511`). Both results match expectation, exit 0, no timeout, guest-shutdown lifecycle accepted.
- x86: `target/remote-evidence/spark-2/run.SygMGScI/logs/run-1793010321235152644-103038/`; Pass `1793010322952051995`, Fail `1793010327342846383` (suffix `103038`). Expected exits 33/35, no timeout, both verdicts accepted.

Both session logs show 30 memory runtime tests (3 address, 3 boot-map, 6 encoder, 5 manifest, 13 builder) and two compile-fail doctests passing, with the normal host/policy checks. All four builds report actual ELF layout verification; all four boots report diagnostic verification. Source manifests, image hashes, commands, provenance, serial logs, QMP logs and results are retained with those runs. Hash comparison found no differences between either captured source manifest and the reviewed memory source/tests, architecture Rust/linker files, kernel main, xtask main, unsafe budget or the two new scripts.

Final encoder/source hashes also match the focused evidence record:

```
b2621079b1028625b4d86d7fc23f4e4c5823de390aaba0c1b1dbba8893c208e7  arch/aarch64/paging.rs
c2a7564a03cb32fbfe4d956f7db3df3c07062bea7c9e44e7c051504a9c536322  arch/x86_64/paging.rs
94fe4681a48c63f77db2168f32d5fe869649a7b74f530d10f7ec8107f85d3cfc  kernel/memory/tests/encoders.rs
3753d48fde56fe272405bc3c89488cda702f9bb18621b79992aa51e9c4833aae  kernel/memory/src/tables.rs
```

Earlier incomplete-module failures are not passes. The subsequent `run.msFB5S2v` ARM success / `run.UtKXlXxx` x86 layout failure is also only partial evidence; the final runs above supersede it after the explicit GOT fix. No tests were rerun for this review.

## Remaining takeover gate

The accepted result is a bounded numeric foundation, pure encoders, checked linked-image boundaries and read-only diagnostic evidence. The inherited address space is still in use. Permanent table/firmware/UART ownership, live-stack retention, trusted hardware-state/cache validation, instruction-level activation review, actual-root whole walks and permission/retired-mapping negative guests remain required by the design audit. Their absence does not block this preparatory tranche, but does block takeover acceptance and the corresponding ledger deletions. All M1 expiry gates remain unchanged.
