# Component unwind acceptance — 2026-10-26

Disposition: **approve BOOT-ABORT retirement for the tested native, single-address-space, single-CPU owned component graph boundary on both architectures. No runtime acceptance blocker remains in this scope.** The parent may remove that entry and run the policy check without repeating unchanged guest runs. This does not approve all of M1 or the desktop goal.

This independent round read retained remote evidence over SSH, inspected saved ELF disassembly and source hashes, and reviewed the local boundary and runner. It ran no tests, builds or VMs, changed no source or ledger, and created no agents or commits. Only this audit was written. The earlier source audit's runtime block is superseded by the corrected evidence below; its exact unsafe-site approval and vendor trust limits remain applicable.

## Evidence and provenance

- ARM, Spark 3, KVM: `/home/crab/Projects/AluminOS-runs/run.Ix5hW6vY/target/xtask/logs/run-1793019234689774778-2341575`.
  Manifest SHA-256: `35cd331fbe3dc018246e064299a6c0dce1fba94bf1ed15a109e8695c2431738d`.
- x86, Spark 2, TCG: `/home/crab/Projects/AluminOS-runs/run.900UTFMg/target/xtask/logs/run-1793019373260779864-1751698`.
  Manifest SHA-256: `2a93764fb98cd22f98d01a23b0107ba21c6ac80d112dbbd907a22d113623f747`.

Independently hashed all 266 retained source files in each snapshot: zero mismatches against its manifest. Comparing each manifest against the workspace found only audit-document changes: ARM's runtime-matrix and unwind-source audits, and x86's runtime-matrix audit. Runtime, build configuration, lockfile, vendor, linkers, harness and policy bytes matched. Different manifest hashes therefore do not indicate different runtime implementations.

Retained commands build from the captured source directory with nightly-2026-10-26, rustc `76456a688bc0ed897fa23a677d4ddb5b3fdb575a`, `--locked`, and `-Zbuild-std=core,alloc -Zbuild-std-features=`. Both target configurations explicitly select `-C panic=unwind`; kernel main rejects a non-unwind strategy at compile time. Fatal commands select `test-component-fatal`, separately from deliberate `test-fail`. QEMU commands use one CPU, ARM virt/KVM and x86 q35/TCG with isa-debug-exit, respectively.

Direct hashes of the six retained boot kernels matched their per-case `image.sha256` records:

| Architecture | Case | Kernel SHA-256 |
| --- | --- | --- |
| ARM | pass | `80e811249a7ae3d3c38a8ca47dbafa1219dd8dcbd769b660b076e695f3414b40` |
| ARM | fail | `e3a68687a363451cd698aca6aade6f5d9a482a1da0e785ad3e5115c9abd0e267` |
| ARM | component-fatal | `a2df23e5607ce483ede9c67873f3db48e8353f1090f823fab1bcef3f624b5581` |
| x86 | pass | `add955903a178c9af34280984399b53b1e3de3becabb8698e1c86b45751c5de6` |
| x86 | fail | `8db136769ea3a423c33d434f096a4e977c937e7dec5db9e45798e1a1b99091c9` |
| x86 | component-fatal | `0f80810b53a96ff5a096316b9e7bf992d59238197894593fbc3e3d101e15428b` |

Saved normal ELF disassembly independently confirms native `rust_eh_personality` and effective catch landing pads: ARM `0xffffffff80003eec`, calling `do_catch` at `0xffffffff80003ef4`; x86 `0xffffffff80002adb`, calling `do_catch` at `0xffffffff80002ae3`. Thus this is actual corrected catch code generation, not merely retained frame sections or an intended Cargo profile.

## Runtime findings

Both normal and deliberate-FAIL images contain exactly the expected ordered component sequence: begin, cycles 1 and 2, restart=ok. Each cycle reports `caught=1 drops=3 heap-before=592 heap-after=592 fresh=1 sentinel=1`. All four logs first establish owned active roots, ACPI reread checksum success and RAM-FS CRUD. ARM reports two active roots `[5a4f4000, 5a4f5000]`; x86 reports one `[1a02f000, 0]`.

Both destructor-fatal logs first establish the same takeover/ACPI/RAM-FS prerequisites, then emit `COMPONENT begin`, `COMPONENT FATAL recursive-panic`, and a single `TEST FAIL`, without cycle or restart success. ARM exits 0 with QMP `SHUTDOWN`, `guest=true`, reason `guest-shutdown`; x86 exits 35 through its failure board path. Normal success exits 0 with guest shutdown on ARM and 33 on x86. Deliberate-FAIL uses the corresponding failure outcome. All have `timeout=false`, no rejected lifecycle event, and the expected classifier verdict. No `unwind-returned` failure is accepted as destructor-fatal proof.

Independently read all eighteen retained case results and serial records: nine expected outcomes on each architecture, comprising pass, deliberate fail, component fatal, capacity, malformed table, write text, write rodata, execute data and retired alias. The six memory cases per architecture retain the expected rejection/fault/pass records. Local retained session logs additionally contain all eighteen final `verified serial, probe and board exit` lines, after the runner's behavioral verifiers, so this conclusion does not rely solely on the earlier-written `result.txt` files.

Both session logs retain `arch-check: BOOT-ABORT: expired at M1 (current M1)` and both `host-result.txt` files retain the arch-check failure. The parent reports aggregate exit 1; this audit does not relabel those invocations green. Runtime acceptance now supplies the missing evidence needed to retire that entry; a subsequent policy-only check must establish the updated ledger's result.

## Accepted scope

The private monomorphic catch owns the allocated RAM filesystem graph across nested Rust frames. Three real cleanup guards run; the filesystem map, strings and file vector unwind, and catch releases the exception and owned payload before live heap measurement. Fresh CRUD and the independent sentinel are checked before each record. Repeating this twice in one boot establishes the demonstrated cleanup and fresh-instance restart, with measured reclamation on the shared allocator. The fatal destructor takes the recursive-panic branch before attempting a second exception allocation. The explicit native unwind configuration and retained implementation use no Linux component protocol.

This satisfies BOOT-ABORT's removal condition for this real boundary. Fatal behavior remains appropriate outside the established boundary and for irrecoverable cleanup failure. Approval is not a general component loader/supervisor, arbitrary leaked-resource reclamation, process isolation, arbitrary unsafe-code recovery, foreign unwinds, IRQ/SMP safety, or a per-component heap claim. Future integration must preserve this ownership contract or obtain new review. Safe UI/scene integration was not assessed in this focused acceptance round.
