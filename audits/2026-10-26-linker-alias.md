# Linker-alias correction review — 2026-10-26

Verdict: **approve the narrow source correction; no additional source blocker found in the runtime linker-symbol comparison scan. This is not takeover acceptance.** Negative probes and the remaining runtime audit are outstanding. No hacks or ledger gates may be removed on this review's authority. The prior integration audit's FS/GS blocker remains closed; this is a new review round, not a reopening of that issue.

## Scope and directly inspected evidence

Read `audits/2026-10-26-takeover-integration.md`, current caller/manifest code, both linker scripts, ARM transition assembly and its symbol consumers, x86 fault symbol use, and the ELF layout verifier and its xtask invocation. Repository-wide Rust searches for extern declarations, link names and raw address acquisition found no further runtime linker-boundary consumers requiring an alias-equality check. The working tree contains the larger integration diff; this verdict covers the reported incremental alias correction, not a new approval of that whole diff.

Read-only SSH inspection was performed exclusively on **spark-2**. No spark-1 access, tests, builds, guests or child agents were started. Only this audit file was written. Original retained evidence root:

`spark-2:/home/crab/Projects/AluminOS-runs/run.vPuZmtt5/target/xtask/logs/run-1793013466813867620-666374/`

- `x86-diagnostic-2/registers.txt` records `RIP=ffffffff80002e42`, `HLT=1`. Remote `llvm-objdump` of `build/x86_64/pass/cargo/x86_64-unknown-none/release/aluminos-kernel` identifies `core::panicking::panic_fmt` at `ffffffff80002e40`: CLI, HLT, then the jump at `ffffffff80002e42` back to that halt loop.
- The retained `source/kernel/src/main.rs` takes `image_start` from `__image_start` and `sections[0]` from `__requests_start`. Current `boot_memory::prepare` at lines 37–38 rejects unequal starts with `image symbols disagree with Limine`.
- In the original ELF, `kernel_main` compares the response base against `ffffffff80000000` at `ffffffff800029e8`; the equal branch falls through to argument setup and an unconditional call to `core::result::unwrap_failed::<&str>` at `ffffffff800029ff`. The unequal branch goes to `assert_failed`. Thus passing the base check cannot continue into takeover in that artifact. The call supplies a string length of `0x22`, matching the 34-byte source error above. The exact string identification is supported by the source and parent's diagnosis; its bytes at the call's string address were not independently decoded in this review.
- Remote `readelf --wide --symbols` confirms both `__image_start` and `__requests_start` equal `ffffffff80000000` in this very ELF. This excludes a real mismatch between those linked boundaries as the cause. The emitted unconditional error is consistent with optimization based on distinct extern static identities before linker alias resolution; no compiler IR/pass trace was inspected.

## Correction and repeated-pattern scan

`kernel/src/main.rs:126–141` now obtains both `image_start` and `sections[0]` from the same `__requests_start` declaration, and removes the `__image_start` extern declaration. The end boundary already uses the same `__image_end` declaration in both places. Inlining may now fold these consistency checks to success, which is correct for this caller. The runtime comparison against the actual Limine `image.virtual_base` remains. Physical translation, extent validation, classification and manifest validation are unchanged by this correction.

Both linker scripts still define the image start and requests start at the initial image address. `scripts/test-kernel-layout.py:38` independently compares their actual ELF symbol values; it also requires nonempty, page-aligned, contiguous permission-matched LOAD extents and allocated-section coverage. `xtask/src/main.rs:134–139` invokes this check on the built kernel before copying it into the boot image. Moving alias identity out of a comparison between distinct Rust statics therefore does not remove the linked-image equality gate. This review read that verifier but did not execute it.

No second instance of the defect was found:

- Main's remaining exported starts and end delimit nonempty ordered extents; adjacent end/start aliases in the scripts are not declared and compared as distinct Rust statics. `boot_memory.rs:37` compares the supplied numerical endpoints, now sourced from one symbol per endpoint. Its range/order checks and image-offset arithmetic do not require distinct static objects to share an address.
- ARM's four address-only transition statics (`arch/aarch64/transition.rs:32–36`) denote start, end, low entry and vectors at genuinely distinct assembly locations. Bounds/offset checks at `arch/aarch64/memory.rs:257–274` do not depend on their equality. VBAR readback at line 365 compares runtime hardware state to the vector address. The assembly does alias `__aluminos_transition_start` with the function `__aluminos_switch_roots`, but current Rust calls the function and uses the start for extent calculation; it does not compare those two identities for equality.
- x86's `aluminos_x86_fatal` is a single extern function used as a handler target. Owned storage and field addresses refer to real allocations, not duplicate linker aliases. No matching alias-equality pattern was found there.

These are source findings, not a general claim that arbitrary address-only extern statics or all possible future linker layouts are optimizer-safe. Final emitted-code/runtime review remains a separate condition.

## Concurrent parent evidence and limits

During review, the local parent log `/tmp/aluminos-takeover-alias-fix.log` reported all four normal cases verified for serial and board exit, with post-switch mapping/ACPI verifier success. Retained run locations reported by that log:

- ARM: `spark-3:/home/crab/Projects/AluminOS-runs/run.YMQpuhcy/target/xtask/logs/run-1793014414125518199-1472697/`, cases `aarch64-Pass-1793014416604802129-1472697` and `aarch64-Fail-1793014422954858857-1472697`.
- x86: `spark-2:/home/crab/Projects/AluminOS-runs/run.ztrUYZFY/target/xtask/logs/run-1793014435221677452-840833/`, cases `x86_64-Pass-1793014437910588807-840833` and `x86_64-Fail-1793014443280940877-840833`.

These are independently read **parent log reports**, not independently rerun guests or audited replacement ELFs/serial artifacts. The earlier ARM first-pass green and x86 deterministic failure were also supplied in the review brief. Normal deliberate Fail cases do not establish permission-fault or capacity-negative behavior. The correction removes the demonstrated source cause and the parent's normal matrix reports progress past it; neither fact discharges remaining negative probes, final runtime audit, or takeover/ledger acceptance.
