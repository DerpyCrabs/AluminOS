# Scoped memory and filesystem acceptance — 2026-10-26

**Verdict: accept owned bootstrap memory, retained storage and actual heap-backed filesystem boot operations on both targets. Approve retirement of BOOT-4K, BOOT-STATIC and BOOT-UNSAFE for the reviewed implementation. No remaining code blocker was found for those retirements. Keep BOOT-ABORT open. This is neither M1 acceptance nor final-goal acceptance.** The ledger was not edited.

This focused independent review read the filesystem-memory matrix, negative-probes review including its SP0 amendment, heap/filesystem integration, owned-storage and positive-takeover runtime audits. It inspected the current heap caller/allocator, filesystem interface, retained ownership, relevant probe/parser corrections and unsafe boundaries. Read-only SSH accessed saved evidence on spark-2 and spark-3 only. No builds, tests, guests, agents or Spark1 access occurred; only this report was written. Earlier reviewed transition/ownership mechanisms were taken as the source baseline, not audited anew.

## Actual retained outcomes

Evidence roots:

- spark-3: `/home/crab/Projects/AluminOS-runs/run.UXACvIy2/target/xtask/logs/run-1793017454410351337-2024993/`
- spark-2: `/home/crab/Projects/AluminOS-runs/run.KKq0m42e/target/xtask/logs/run-1793017516135411460-1406369/`

Both run-level `source-manifest.json` hashes were independently read/recomputed as `f98c1f46e16e73e40f8ed950333c6f670c68600d486dad3cd990f29c32927061`. The retained copies of `kernel/src/main.rs`, `kernel/src/heap.rs`, `arch/aarch64/memory_probe.rs`, `xtask/src/memory_probe.rs` and `services/filesystem/src/lib.rs` have identical hashes on both runners and in this checkout. This review did not repeat the full source/image hash audit or linked-artifact inspection; those remain the matrix and prior runtime-review evidence.

Read all sixteen saved serial and result files and their QMP shutdown records, not just the aggregate success claim:

| Cases on each target | Observed evidence |
| --- | --- |
| Pass and deliberate Fail | Owned-memory report, actual roots, successful post-switch ACPI reread, then RAM-FS CRUD success, then the expected TEST result |
| Capacity | Build/capacity rejection, unchanged roots, activation-calls=0, injection-count=1, TEST PASS |
| Malformed table | Verify/descriptor rejection, unchanged roots, activation-calls=0, injection-count=1, TEST PASS |
| Write text / write rodata | ARM vector0/status `0x9600004f`; x86 vector14/status3 |
| Execute data | ARM vector0/status `0x8600000f`; x86 vector14/status17; full64 mask on both |
| Retired alias | Address `0x20000000`; ARM vector0/status `0x96000006`; x86 vector14/status0 |

Every post fault reports matching actual/expected PC and address, exactly one fault and restored=1, followed by probe pass and TEST PASS. ARM data-abort masks are `0xfffffffffe0007ff`; all x86 masks are full64. The source now selects the full execute mask, resolving the earlier parser blocker. ARM's SP0/SPx amendment checks the vector slot against captured SPSel and saved PSTATE; accepting observed slot0 is not accepting an arbitrary vector.

All sixteen results have timeout=false and rejected_event=false. ARM exits0 with QMP guest=true/guest-shutdown. x86 exits33 for Pass and negative cases,35 for deliberate Fail, with no shutdown event. Normal ARM images report two roots,271 tables,133694 leaves; normal x86 images one root,267 tables,133479 leaves, all page-size4096. Thus the larger heap-bearing image is covered by the positive evidence; negative images separately exercise the reviewed protection mechanism.

## Retirement decisions and caller safety

**BOOT-4K: removal approved.** Reviewed authentic backing, activation/readback and fresh whole-tree walks, together with these explicit capacity/corruption/write/NX/alias outcomes, discharge the outstanding finite bootstrap acceptance gate. Inherited large pages are no longer the post-takeover policy. This is acceptance for the supported two-target boot path, not arbitrary hardware or runtime mapping mutation.

**BOOT-STATIC: removal approved.** The replacement is permanent ownership and retention, not disappearance of every static. Final/transition table owners retain private one-shot backing; ACPI owns stable metadata and its copied reservation inventory while firmware/image/stack mappings remain retained; the sole console remains exclusively held. These reviewed lifetime interfaces prevent scratch reuse/reacquisition and preserve the live consumers across takeover. No reclamation, additional driver, IRQ/SMP lifetime or component ownership model is thereby accepted.

`kernel/src/main.rs:219–265` retains the authentic `Active` local through heap initialization and the smoke, then reaches diverging board exit without dropping/reclaiming its backing. The authentic linked image bounds flow from validated preparation/takeover; heap initialization checks the complete allocator object. Its private arena and metadata lie in retained normal WB RW/NX image data. The sole-CPU, masked-interrupt, nonreentrant contract matches this caller. Numeric bounds alone are not treated as authority. Allocation occurs only after takeover and ACPI reread. Approve the exact main ceiling **17**, heap **6**, and standalone heap-test **7**, with no reserve or wider permission.

**BOOT-UNSAFE: removal approved independently of guest success.** Its stated removal condition is met by the reviewed trusted boot binary/modules, architecture/board boundaries and isolated ACPI FFI crate, with per-file budgets, while ordinary memory and filesystem crates enforce `#![forbid(unsafe_code)]` (`kernel/memory/src/lib.rs:2`, `services/filesystem/src/lib.rs:2`). The serial abstraction also forbids unsafe. The bootstrap entry binary is a trusted boundary, not an ordinary runtime component; moving it to another filename is not a necessary fix. No concrete additional code is required for this retirement. New ordinary component crates must carry the same prohibition, and new trusted authority still needs explicit review/budgeting. The lexical budget checker is not a substitute for C/assembly review or universal enforcement on future crates.

## Filesystem scope and remaining blocker

`kernel/src/main.rs:330–346` exercises actual directory/file creation, content write/read, truncate/readback, listing and removal through safe Rust calls before emitting success. `Filesystem` exposes backend-neutral paths, metadata, owned listings and buffered I/O, with no RAM internals, POSIX descriptors or architecture types. A future ext4 backend can implement this contract; persistence, flushing, block devices and full Unix naming semantics are not claimed.

**BOOT-ABORT remains blocking for M1/runtime acceptance:** `kernel/src/main.rs:319–327` still halts on panic/allocation failure, and `HACKS.md:40` still requires tested component unwind/restart boundaries. The bootstrap heap and CRUD success do not supply those boundaries or waive their expiry. No speculative hardening or further memory matrix is requested.

Parent follow-through is documentary: retire the three approved ledger entries and update ROADMAP's memory acceptance/unsafe status and latest-evidence pointer (`ROADMAP.md:72,78–80`) to this scoped result while retaining its explicit unimplemented runtime/restart and device/UI work. This review intentionally leaves both files untouched. The achieved result is filesystem boot operations green on both targets; next work remains components and device/UI prerequisites, subject to the open BOOT-ABORT gate.
