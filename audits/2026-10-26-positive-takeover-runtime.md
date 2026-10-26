# Positive takeover runtime evidence review — 2026-10-26

Verdict: **the retained four-case positive matrix is corroborated. No blocking source/linked-artifact mismatch found in the inspected transition, post-switch root inspection, or ACPI reread paths. This is not takeover acceptance.** Capacity, corruption, permission and retired-alias negative experiments remain outstanding. No hack deletion, expiry change, ADR-0006 completion or M1 acceptance follows from these positive runs.

## Scope and provenance

Read the first-matrix, integration, linker-alias, ARM-transition and x86-transition audits. Inspected retained source, serial, QMP, verdicts, commands, provenance, hashes and final ELF instructions through read-only SSH on spark-3 and spark-2 only. No tests, builds or guests were rerun; no spark-1 access, child agents, implementation edits or commits occurred. Only this audit was written. Source line references below refer to the retained `source/` trees; earlier audit line numbers have drifted.

Evidence roots:

- ARM: `spark-3:/home/crab/Projects/AluminOS-runs/run.YMQpuhcy/target/xtask/logs/run-1793014414125518199-1472697/`
- x86: `spark-2:/home/crab/Projects/AluminOS-runs/run.ztrUYZFY/target/xtask/logs/run-1793014435221677452-840833/`

Independently recomputed both `source-manifest.json` hashes: **`bf0caea21e538ea449ff5fa8beab653eed8c561e4a5a0cd62920f8af21a79c76`**. All **183** listed source files on each runner match their recorded hashes; both case-level manifest copies match their run manifest. Every entry in all four `image.sha256` files matches the retained FAT directory. Each FAT `kernel` is byte-identical to its corresponding release `aluminos-kernel` ELF. Current firmware CODE and template VARS files also match the recorded firmware hashes. Writable per-case VARS are runtime outputs, not expected to equal the pristine template.

The recorded builds use the retained source directory, `--locked`, release mode, nightly-2026-10-26, and the correct target; Fail adds `test-fail`. Provenance records rustc `76456a688bc0ed897fa23a677d4ddb5b3fdb575a`, LLVM 23.1.4. This verifies consistency of the retained evidence, not a newly reproduced build or cryptographic attestation of historical execution.

Kernel SHA-256 identities:

| Case | SHA-256 |
|---|---|
| ARM Pass | `ee2bd2e7fcd3f059e518076f8281af61de7dff4dbb0b0ac96f88fb71371efee0` |
| ARM Fail | `e305365188f8abfd26b4d458d6193ebaac02873bfecd5c6d8f529effd7311fd6` |
| x86 Pass | `4a6b8296e642686db2e2a6838e88ce95cccbefa2c6a1af1f2e5128fb11a2c99d` |
| x86 Fail | `a6e8c03288cf088fdcd5c604a84977057798b16818aa1b469491f62297d12a34` |

## Observed outcomes

| Retained case directory | Serial outcome | Process/QMP evidence |
|---|---|---|
| `aarch64-Pass-1793014416604802129-1472697` | TEST PASS | exit 0; guest=true, reason=guest-shutdown |
| `aarch64-Fail-1793014422954858857-1472697` | TEST FAIL | exit 0; guest=true, reason=guest-shutdown |
| `x86_64-Pass-1793014437910588807-840833` | TEST PASS | debug-exit 33; no shutdown event |
| `x86_64-Fail-1793014443280940877-840833` | TEST FAIL | debug-exit 35; no shutdown event |

All verdicts record `timeout=false`, `rejected_event=false`, and `Ok` of the expected result. All four QEMU stderr files are empty. ARM commands use virt-8.2, KVM, host CPU, one vCPU and 512 MiB; x86 uses pc-q35-8.2, TCG, Nehalem-v1, one vCPU and 512 MiB. Each command references its own retained image and VARS. QMP records capability negotiation and RESUME; x86 additionally records RTC_CHANGE, which is not a shutdown or fault result.

Both ARM serial files report roots=2, tables=267, leaves=131624, page-size=4096, actual roots `[5a4f5000, 5a4f6000]`. Both x86 files report roots=1, tables=263, leaves=131408, page-size=4096, actual roots `[1a02f000, 0]`; zero is the unused reporting slot. Every case reaches `ACPI reread checksum=ok` after OWNED-MEMORY and before TEST. No MEMORY ERROR appears. These are real retained log observations, not merely the parent aggregate log's assertions.

## Final linked ARM transition

The actual booted ELF places the transition at `ffffffff80002000..ffffffff80003000`, low entry at `ffffffff8000203c`, and vectors at `ffffffff80002800`. The complete transition page, including all sixteen vector slots, is byte-identical between Pass and Fail; its SHA-256 is `33f23421c2471e6438a82aa48b310f9a7b9da9dc60e2a18db8b6b049e16a698d`. It lies inside the RX LOAD segment. Both ELFs have the expected contiguous page-delimited requests/text/rodata/data-BSS LOAD segments and no additional allocated section in the displayed section-to-segment mapping.

The final instructions match `arch/aarch64/transition.rs:51–100`, including the easily missed final retirement:

- `...2004`: ADR x6 resolves to the **high** continuation `ffffffff80002074`; `...2008`: ADR x7 resolves to high vectors `ffffffff80002800`.
- `...2018`: TTBR0=x0 (empty), ISB, VMALLE1IS at `...2020`, DSB ISH, ISB; DSB ISH then TTBR0=x1 at `...2030`, ISB, BR x4.
- `...203c`: low VBAR=x5, ISB; DSB ISH, TTBR1=x0 at `...2048`, ISB, VMALLE1IS at `...2050`, DSB ISH, ISB; DSB ISH, TTBR1=x2 at `...2060`, ISB. High VBAR=x7 at `...2068`, ISB, BR x6 at `...2070`.
- **`...2074–...2098`: DSB ISH; TTBR0=x0; ISB; VMALLE1IS; DSB ISH; ISB; DSB ISH; TTBR0=x3; ISB; RET.** No temporary-root-to-final-root shortcut, missing completion barrier or early return appears.

There are no stack/data accesses or calls within this leaf; it preserves SP/LR and the reviewed callee-saved registers. Every vector slot is DAIFSet followed by a branch to its own branch instruction, with 128-byte spacing. These are fatal loops, not reporting negative-test handlers.

The linked caller at `ffffffff8000772c–...774c` passes the real empty and temporary roots, final upper/lower roots, and the symbol-derived aliases using base `0x20000000`, then calls the transition. The source derives/checks the aliases and full code span at `memory.rs:248–273`, verifies both table owners at `:315–344`, and orders the arguments at `:349–355`.

Immediately after return, `...7750–...7778` executes real MRS reads, including TTBR0 at `...7768`, TTBR1 at `...776c`, VBAR and DAIF. `...7788–...77c8` compares controls, vectors, masks and roots; `...77e0` calls `inspect_roots` with those read values. This corroborates `memory.rs:358–378`. The same boundary/readback sequence is present in Fail. ARM Pass and Fail are not globally byte-identical: for example, `inspect_roots` at `...5eac` branches to `inspect` at `...5088` in Pass and `...5740` in Fail. Both are genuine fresh-inspection branches; layout differences are not an omitted check.

## Final linked x86 path and fresh inspection

The ELF confirms `__image_start == __requests_start == ffffffff80000000`. Retained `kernel/src/main.rs:130–141` uses the single Rust symbol for both inputs and still compares against the Limine image VA. The approved alias fix is present; the old unconditional-error artifact is not being reused.

At `ffffffff80004705–...4733`, the final installer contains bootstrap LIDT, XOR EAX, null FS/GS loads, LGDT, balanced far-return CS reload, DS/ES/SS reloads, LTR, and final LIDT. This matches the focused integration correction. At `...401a–...4029`, PUSHFQ/POP and the IF test precede adjacent **MOV to CR3 at `...4025` and MOV from CR3 at `...4029`**. Root equality is checked at `...4038`. The activation, fault-installation and inspect-roots code spans inspected are byte-identical in Pass and Fail.

The integrated caller invokes activation at `...797d`, fresh validation at `...79f4`, compares the recaptured root at `...7a09`, and calls `inspect_roots` at `...7a29`, matching `arch/x86_64/memory.rs:156–164`. The latter checks root identity at `...3208` and calls the walker at `...3229`; it does not return the previous verification report.

For both architectures, `kernel/memory/src/tables.rs:153–168` compares hardware-supplied numerical roots to owned root identities before a fresh `inspect`. That walk uses allocated physical identities, checks reachability and exact manifest coverage (`:394–439`), and reads backing through volatile loads (`kernel/src/boot_store.rs:131–137`). ARM's final owner cannot resolve temporary-arena child pages, and its final manifest omits the temporary code alias. This is a software walk of the actual selected table identities under the reviewed storage/identity contract, **not an external hardware page-table dump or a direct observation of TLB contents**.

## ACPI claim and remaining limits

Retained `kernel/src/main.rs:186–205` rereads MADT, MCFG, FADT and present SPCR bytes with volatile loads and checks each byte sum before printing success. The optimized ARM ELF retains the byte-load loop at `ffffffff80008794–...87a4` and failure gate at `...87b8`; x86 retains byte reads at `ffffffff80007c5b–...7ca0` and failure gate at `...7cb6–...7cb9`. Both occur after activation, fresh inspection and root reporting. Thus the checksum marker is supported by emitted post-switch reads, not an optimized-away recheck or cached pre-switch result.

This establishes access to those retained ACPI table slices, live stack/calls, console and board exit for these cases. It does not establish all firmware bytes, AML execution, firmware immutability, maximum stack depth, or hardware denial of forbidden accesses. The serial boot-state records are explicitly pre-console/unvalidated; post-switch raw controls are not independently dumped. Their predicates are supported here by the linked capture/check path and its successful continuation, not by a separate monitor register capture. The log parser `scripts/test-memory-takeover.py:8–16` checks marker counts/order and bounds, not page tables or the numerical active-root line itself; this audit traced those stronger claims through the emitted caller and walker.

**Remaining acceptance blockers:** capacity exhaustion, corrupted-table rejection, permission faults and retired-alias faults still require their separately designed bounded experiments and explicit diagnostic outcomes. The deliberate `test-fail` choice at `main.rs:206` exercises result/exit handling only. Neither fatal vector spins nor a timeout would discharge a negative experiment. The prior architectural/environment assumptions remain in force; these finite positive observations authorize no broader acceptance or ledger removal.
