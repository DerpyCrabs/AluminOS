# First positive owned-table matrix — 2026-10-26

Status: positive runtime evidence only. Negative protection/capacity/corruption
experiments and final independent acceptance remain outstanding. No hack is
removed, no expiry changes, and no M1 or desktop acceptance follows.

## Reproduction and correction

The first aggregate run booted ARM/KVM through takeover, but x86/TCG timed out
after `ABI stack aligned=true`. Exact failing evidence remains on spark-2:

`/home/crab/Projects/AluminOS-runs/run.vPuZmtt5/target/xtask/logs/run-1793013466813867620-666374/`

The original Pass image was reproduced twice without source/image changes, with
fresh private firmware VARS. `x86-diagnostic-1` records exception tracing;
`x86-diagnostic-2/registers.txt` records HLT=1 and RIP `ffffffff80002e42`, in
`core::panicking::panic_fmt`. Neither diagnostic is an acceptance run. No flaky
outcome was observed, and neither used record/replay.

`llvm-objdump` of the retained ELF shows `kernel_main` ending in an unconditional
`unwrap_failed` after the Limine image-base check; its string is `image symbols
disagree with Limine`. `nm` shows `__image_start` and `__requests_start` both at
`ffffffff80000000`. Rust had two distinct extern-static identities, allowing the
optimizer to fold their equality check to false despite linker aliasing. The
fix uses `__requests_start` for both numeric inputs and removes the redundant
Rust declaration of `__image_start`. Actual ELF symbol equality remains checked
by `scripts/test-kernel-layout.py`; image identity is still checked against the
Limine response. No memory-map validation or hardware-state gate was weakened.
The existing guest takeover verifier failed before and passes after this fix.

## Green aggregate command

`./scripts/remote.sh test --target all`

Exit 0. Local command log: `/tmp/aluminos-takeover-alias-fix.log`. All host,
policy, linked-image and guest checks in that command passed. No tests/builds
ran locally. Both source-manifest SHA-256 values are identical:

`bf0caea21e538ea449ff5fa8beab653eed8c561e4a5a0cd62920f8af21a79c76`

Compiler: nightly-2026-10-26, rustc `76456a688bc0ed897fa23a677d4ddb5b3fdb575a`,
LLVM 23.1.4. Exact source copies, image hashes, firmware hashes, QEMU command,
serial, QMP and verdicts remain in each retained remote evidence tree.

ARM/KVM on spark-3:

`/home/crab/Projects/AluminOS-runs/run.YMQpuhcy/target/xtask/logs/run-1793014414125518199-1472697/`

- `aarch64-Pass-1793014416604802129-1472697`: PASS, exit 0, QMP guest-shutdown.
- `aarch64-Fail-1793014422954858857-1472697`: deliberate FAIL, exit 0, QMP guest-shutdown.
- Both: 2 roots, 267 table pages, 131624 leaves, page size 4096; actual roots
  `5a4f5000`, `5a4f6000`; post-switch ACPI checksum succeeds.

x86 q35/TCG on spark-2, pinned Nehalem-v1:

`/home/crab/Projects/AluminOS-runs/run.ztrUYZFY/target/xtask/logs/run-1793014435221677452-840833/`

- `x86_64-Pass-1793014437910588807-840833`: PASS, debug-exit 33.
- `x86_64-Fail-1793014443280940877-840833`: deliberate FAIL, debug-exit 35.
- Positive image: 1 root, 263 table pages, 131408 leaves, page size 4096;
  actual CR3 `1a02f000`; post-switch ACPI checksum succeeds.

Local evidence copies are under `target/remote-evidence/spark-3/run.YMQpuhcy/`
and `target/remote-evidence/spark-2/run.ztrUYZFY/`. They exclude writable VARS,
source copies and build outputs; those remain on the runners.

These runs exercise actual-root inspection, retained stack use, serial,
firmware reads and board exit. Deliberate FAIL checks the harness verdict; it
is not an invalid-table, permission-fault or exhausted-capacity experiment.
