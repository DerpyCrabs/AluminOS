# Implementation responses to initial bootstrap audit

This is the author's response, not independent acceptance. Original findings stay
in the two independent reports. All implementation verification below used Sparks.
The first code reviewer ran its narrow host checks locally; those checks are not
used as acceptance evidence because the owner requires runner execution.

## B1: x86 ABI alignment

Added an assembly callee-entry check before the Rust prologue and included its
result in guest test success. Before the fix, the real x86/TCG image reported
FAIL/35 when PASS was expected. Evidence on spark-2:
`~/Projects/AluminOS-runs/run.YjvuSWJV/target/xtask/logs/x86_64-Pass-1793006582242232320-3623305`.
Then aligned RSP before CALL. Both images passed their expected outcomes:
`x86_64-Pass-1793006646897240366-3636228` and
`x86_64-Fail-1793006651055601270-3636228` under the same logs directory.
The ARM entry checks its AAPCS stack congruence as well.

## B2: firmware-described MMIO overlapping retained memory

Added `SerialPort::validate_mmio_page` and a private-field `SerialMmioPage`
descriptor. The kernel passes every non-Reserved Limine map region as protected;
this includes usable, image, bootloader, ACPI, framebuffer and mapped-reserved
memory. The board cannot reach its mapper through the console path without this
check. Whole-page overlap and arithmetic overflow fail closed. The single-CPU
board still owns exclusive access; this is not a general device resource manager.

The forged-SPCR regression was run before implementation and failed (missing
validation API), then passed on spark-3. It covers six separate protected regions,
a one-byte page-tail overlap, range overflow, and the valid firmware device case.
No extra unsafe operations were introduced.

## R2: omitted host tests

`cargo xtask test` now runs the ACPI/serial/harness tests, SPCR and source-policy
regressions, and architecture lint before booting. `cargo xtask host-test` provides
the same host-only suite. The new architecture command first failed as
unimplemented and then passed as part of the integrated host suite on spark-3.

## Open follow-ups at writing

R1/R3 termination reason and immutable provenance, plus policy P2 workspace alias
and nested-output exclusion corrections are being implemented separately. Final
matrix and a fresh independent review must follow before this response is treated
as resolution evidence.

## Additional evidence

After the MMIO exclusion and ARM ABI check, spark-3 KVM boots succeeded for both
expected outcomes: `aarch64-Pass-1793006708076246664-87343` and
`aarch64-Fail-1793006713906178408-87343`, under
`~/Projects/AluminOS/target/xtask/logs/`. The integrated host suite passed first.

Policy P2 corrections reject workspace-inherited dependencies explicitly and limit
excluded output/metadata paths to checkout roots. The policy implementation agent
reports 26/26 tests passing after red regressions on spark-2. Final parent matrix
will independently exercise these through `cargo xtask test`.
