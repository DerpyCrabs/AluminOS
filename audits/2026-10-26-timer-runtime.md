# First timer IRQ runtime matrix — 2026-10-26

Initial status: ARM passed; x86 accurately failed before enabling timer delivery.
The corrected both-target result below is accepted by `2026-10-26-timer-acceptance.md`. No whole-M1, input, production SCI or MSI-X/LPI claim.

Both commands were `cargo +nightly-2026-10-26 xtask test --target <arch>
--case display --timeout 120` in independent runner snapshots. Firmware/acpi was
projected from accepted `fc2dc8e`; in-progress full interpreter and C++ work were
excluded. `PROJECTION.txt` and immutable source manifests record the exact scope.

- ARM spark-3 `/home/crab/Projects/AluminOS-runs/timer.2AosPjkG`, invocation
  `run-1793028354450853306-3997328`, case
  `aarch64-display-1793028365204760388-3997328`: aggregate exit 0, host checks
  passed, actual timer marker `frequency=1000000000 first=1 cancelled=1 second=2
  cancel-ticks=20000000`, final display and acknowledged QMP quit passed.
- x86 spark-2 `/home/crab/Projects/AluminOS-runs/timer.OmzA4qKj`, invocation
  `run-1793028355899894803-3536334`, case
  `x86_64-display-1793028366593998327-3536334`: host checks passed; guest printed
  `AluminOS: IRQ failure=Timer(Unsupported)` and `AluminOS: TEST FAIL`, exited35.
  The display classifier rejected it, with no screenshot or false PASS.
  CPUID capability investigation is pending; no kernel predicate was relaxed.

Evidence copied to `target/remote-evidence/<runner>/<checkout>/logs/`; source,
ELFs and complete emulator artifacts remain on the runners. Source approval is
`2026-10-26-timer-integration-source.md`, with prior low-level reviews in
`2026-10-26-interrupt-source{,-r2}.md`.

The policy gate initially rejected architecture dispatch in the new shared
interrupt test file. Parent moved those existing architecture-specific tests to
`arch/aarch64/interrupt_host.rs` and `arch/x86_64/interrupt_host.rs`, retaining
shared arithmetic/source tests in the original file. No checker exemption or
production-code change. Spark3 snapshot is
`/home/crab/Projects/AluminOS-runs/timer-policy.MjIJEkkW`; `policy.log` is RED, `policy-corrected.log` is
GREEN and `host-relocated.log` passes all eleven relocated/shared tests. Both
actual guest snapshots include this corrected wiring and pass policy.

The timer transcript verifier first rejected the previous mapping guest for
missing timer evidence (`platform-wire.XfqVrDkd/timer-red.log` on Spark3).
The ARM guest is its subsequent real GREEN. The x86 failure remains open.

## Corrected x86 run

The emulator's actual CPUID invariant-TSC advertisement was absent. Patch 0003
adds that capability only for the already fixed-rate opt-in virtual-clock mode;
no kernel predicate, frequency calculation or timer implementation changed.
The separate source review is `2026-10-26-timer-runtime-review.md`.

Harness pin/default root now select Spark2's separately built
`/home/crab/qemu-tsc-deadline-invtsc/build/qemu-system-x86_64`, SHA-256
`f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`.
The ROM manifest pin remains unchanged and passes verification. Original
binary/resources and failed guest evidence remain intact.

The x86-only rerun passed with aggregate exit0 and `host-result.txt = Ok(())`:
`spark-2:/home/crab/Projects/AluminOS-runs/timer.54sRKuyn`, invocation
`run-1793028893329583604-3664792`, case
`x86_64-display-1793028904156548244-3664792`.
Serial reports `frequency=1000000000 first=1 cancelled=1 second=2
cancel-ticks=20000040`. Actual screenshot and acknowledged host quit passed.
Its PPM hash is identical to the accepted ARM/panel capture:
`e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`.
No passing ARM guest was repeated for this host-x86-only correction. Thus the
initial failure is resolved with real both-target evidence; independent
finite-tranche acceptance is recorded in `2026-10-26-timer-acceptance.md`. This does not prove SCI, MSI-X/LPI delivery,
full uACPI, input, general scheduling or browser behavior.
