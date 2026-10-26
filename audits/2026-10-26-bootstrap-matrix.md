# Parent verification: complete bootstrap matrix

Command: `./scripts/ci-matrix.sh` from the desktop checkout, 2026-10-26.
The command dispatches all builds and tests to Spark runners. Exit status: 0.
This verifies the bootstrap harness, not the desktop/Ladybird goal.

| Guest | Runner | Passing image | Deliberately failing image |
|---|---|---|---|
| aarch64 virt/KVM | spark-3 | PASS, exit 0, guest-shutdown | FAIL, exit 0, guest-shutdown |
| x86-64 q35/TCG | spark-2 | PASS, exit 33 | FAIL, exit 35 |

No timeout occurred. ARM QMP records explicitly contain `guest: true` and
`reason: guest-shutdown`. No reset/crash event was accepted. x86 uses its
board debug-exit mechanism and does not require an ARM shutdown event.

Local evidence roots (ignored generated artifacts, remote originals retained):

- `target/remote-evidence/spark-3/run.xp38qFGE/logs/run-1793007699946928474-261047/`
- `target/remote-evidence/spark-2/run.ZLco08nQ/logs/run-1793007719694745961-3829803/`

Their original runner checkouts are respectively
`/home/crab/Projects/AluminOS-runs/run.xp38qFGE` and
`/home/crab/Projects/AluminOS-runs/run.ZLco08nQ` on the named runners.
Each image directory contains result, serial, QMP, QEMU version and command,
source manifest, toolchain provenance, firmware hashes and image hashes.
Private source/build trees and writable firmware VARS remain on the runner.
The parent inspected all four result records, ARM shutdown events and image
hash records. Every file in the tested x86 source manifest matched the local
checkout when checked immediately afterward; subsequent audit documentation
updates are not kernel/harness implementation changes.

Both runs first passed the host suite: ACPI mapper/parser/14-case subprocess
matrix, serial polling, result classification/QMP/timeout/provenance tests,
SPCR fixture, snapshot regressions and all 26 source-policy fixtures. The one
explicitly ignored narrow real-QEMU host probe is covered by the actual QMP
boot runs; it is not counted as a passing unit test. The policy lint passed.

All reported changes remain subject to the independent final bootstrap audit.
No performance comparison, component recovery, strict all-mapping 4KiB claim,
UI, networking, IME, clipboard or native browser behavior is inferred here.

After the initial manifest comparison, the implementation handoff formatted the
`record_provenance` expressions in `xtask/src/main.rs` and appended its verification
notes. Inspection of that diff found only rustfmt whitespace/line wrapping in
Rust, no token or behavior changes. The matrix therefore identifies the tested
pre-format source bytes, not an identical hash of the final formatted checkout.
Passing QEMU runs were not repeated solely for formatting.
