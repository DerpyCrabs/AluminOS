> Historical checkpoint results below. The current incremental build process and
> November 1 measurements are documented in [build-pipeline](../tests/build-pipeline/README.md).

# Harness implementation verification — 2026-10-26

All compilation, unit tests and QEMU execution ran on spark-2. Local work was
editing, syncing and reading evidence. No ARM execution was performed by this
implementation task; the parent owns ARM validation.

## Red-green host checks

In `spark-2:~/Projects/AluminOS-harness-check`:

- `cargo test -p xtask` against initial stubs: exit 101, all four tests failed
  (classification, bounded timeout, normal completion, QEMU arguments).
- After implementation: four passed, including killing/reaping a timed-out
  child while an unrelated sleep process remained alive.
- Added duplicate PASS/FAIL marker regression cases, then ran
  `cargo +nightly-2026-10-26 test -p xtask serial_and_board_exit_must_agree`:
  exit 101 against `any()` classification.
- Replaced booleans with exact marker counts; final
  `cargo +nightly-2026-10-26 test -p xtask`: four passed, 0 failed, 0.06 s.
- `cargo +nightly-2026-10-26 fmt -p xtask` applied on runner; formatted source
  synced back.
- `cargo +nightly-2026-10-26 run -p xtask -- demo`: exit 1, explicitly reports
  unimplemented demo.

`scripts/remote.sh host-test --target x86_64` passed Rust tests and the Python
SPCR checksum/length/address/IRQ/baud/QEMU agreement check. Evidence:
`target/remote-evidence/spark-2/run.6cOkHF1Y/session.log`.

The exact dated toolchain was installed on spark-2 via rustup (user scope,
minimal profile, rustfmt and both freestanding targets). The prior rolling
nightly was not assumed equivalent. No system packages were installed.

## Actual x86 boot result

Command: `scripts/remote.sh test --target x86_64 --timeout 60`

Remote tree: `spark-2:/home/crab/Projects/AluminOS-runs/run.YjvuSWJV`

- PASS: `target/xtask/logs/x86_64-Pass-1793005792402059652-3480112`
  contains one `AluminOS: TEST PASS`, exit 33, timeout=false.
- Deliberate FAIL: `target/xtask/logs/x86_64-Fail-1793005797292501311-3480112`
  contains one `AluminOS: TEST FAIL`, exit 35, timeout=false.

Local copy: `target/remote-evidence/spark-2/run.YjvuSWJV/`, with the complete
session and both result logs. This tested Limine v12.9.4, pinned OVMF,
`pc-q35-8.2` TCG, explicit read-only virtio FAT disk, and injected SPCR whose
UART device is configured from the same board fixture.

Earlier attempts caught and resolved static-vs-PIE linking and QEMU's default
x86 disk attachment rejecting read-only FAT. The ARM default disk attachment
was retained to preserve the parent's verified configuration.

Not claimed: full GOAL.md acceptance, demo, or independent ARM validation.
The parent integrates wider host/architecture checks and final full matrix.

## R1/R3 revision — 2026-10-26

Isolated runner tree: `spark-2:/home/crab/Projects/AluminOS-runs/r1r3.D8utT5PQ`.
No local builds/tests, spark-1 access, kernel target builds, or final VM matrix
were performed in this revision. Parent B1/B2 and policy files were not edited.

- Red: `arm_requires_unambiguous_guest_shutdown_after_result` failed with
  `accepted guest-reset` against the previous exit-code-only classifier.
- Green: xtask library tests passed (7, plus the separately invoked real-QEMU
  smoke test). Real socket fixtures cover fragmented negotiation, queued exit
  events, reset/host-quit/panic rejection, malformed/truncated JSON, and a silent
  connected peer timing out without killing a bystander.
- `real_qemu_negotiates_and_remains_bounded -- --ignored` passed against installed
  QEMU with machine=none; no kernel boot. QMP capabilities/cont acknowledged,
  timeout killed/reaped the child.
- `cargo +nightly-2026-10-26 xtask host-test --target x86_64` passed: ACPI/serial,
  xtask, SPCR, 26 policy fixtures, 2 snapshot fixtures, architecture lint. Full
  output remains at `host-check.log` in the isolated runner tree.
- A subsequent narrow provenance test passed against actual Rust/C tools and
  verified the manifest and running-executable identity fields. Shell syntax
  and architecture lint passed after that final source change.
- Cargo.lock was resolved on Spark2 and copied back. New direct host dependency:
  `serde_json = "1"` (locked 1.0.154). Parent registered its architecture allowlist
  entry and the new Rust file's zero unsafe ceiling.

Semantic changes: QEMU now starts paused until QMP negotiation; ARM certification
requires exactly one guest-shutdown event and no reset/crash event. Each build
uses a private source snapshot and output tree; snapshot sources are read-only
and rehashed after compilation. Evidence paths now nest under an invocation
run directory. Remote evidence retrieval omits build/source/VARS, retaining
those full trees remotely. Snapshot and upload exclusions are root-scoped, with
nested `kernel/src/target` fixture coverage. Symlink/special source inputs fail
closed. This revision does not certify the final dual-target matrix or replace
independent review; both remain parent-owned follow-up work.
