# First framebuffer runtime evidence

Status: actual panels captured on both targets; all twenty guest cases pass and
[independent final acceptance](2026-10-26-display-final.md) finds no scoped blocker.

Final command `scripts/remote.sh test --target all` exits **0**. Full retained runs:

- ARM/KVM, Spark3: `run.AWOUBo4o/target/xtask/logs/run-1793021021002851286-2668128`.
- x86/TCG, Spark2: `run.vhxM5zhf/target/xtask/logs/run-1793021182887062702-2087144`.

Each target passes the original nine memory/component images and the tenth
display image. Both display results have exit 0, timeout false, exactly one
`host-qmp-quit`, no rejected lifecycle event, and checked screenshot plus requested
and acknowledged quit. Both source policy checks pass. Final PPM SHA-256 is
`e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`
on both architectures, identical to both first captures visually inspected below.
No redraw implementation changed between the captures; only harness teardown and
optional CLI forwarding were corrected.

The first focused command was `scripts/remote.sh test --target all --case display`.
Both guests reached owned-root inspection, ACPI reread, RAMFS operations and two
component restarts before presenting the retained scene twice. The final
presentation moves the second panel using its existing node ID and frame storage.

Retained evidence:

- ARM/KVM, Spark3: `run.v8AsE70k/target/xtask/logs/run-1793020593613746580-2588984/aarch64-display-1793020603903509650-2588984`.
- x86/TCG, Spark2: `run.endoyEyy/target/xtask/logs/run-1793020622202635584-1982549/x86_64-display-1793020632516897830-1982549`.

Paths are under `/home/crab/Projects/AluminOS-runs/` on the corresponding runner;
local copies are under `target/remote-evidence/<runner>/<run>/logs/`.
ARM reports WriteBack, x86 WriteCombining; both have pitch 4096 and RGB shifts
16/8/0. Each actual QMP P6 screenshot passes all seven specified pixel samples.
The parent converted each retained PPM to PNG with Pillow on its runner and
visually inspected both: dark background, blue-titled rear panel, green-titled
front panel, expected final overlap and dimensions, no firmware screen remaining.
These are actual scanout captures, not generated mockups or software-only buffers.

Those first harness results remain **failures**. QEMU delivered the expected
host-qmp-quit shutdown and quit acknowledgement, then reset the Unix socket. The
pump incorrectly propagated that final reset. The narrow fix accepts reset only
after checked screenshot, requested/acknowledged display quit, no pending command
and no buffered partial JSON. Premature and non-display resets still fail; process
exit/deadline/lifecycle checks are unchanged. Spark2 regression reproduced errno
104 before the fix and passed afterward. Independent review approved this change.

The next full-suite launch failed before building/booting because SSH omitted an
empty optional fifth argument and the remote script used `$5` under `set -u`.
The actual remote-body fixture with four arguments reproduces this failure.
`${5:-}` fixes the optional-argument check; both remote-forwarding tests then pass
on Spark2 in `/tmp/aluminos-display-harness-isolated` (red/green logs retained).
No guest result is claimed for those failed launch attempts.

The corrected full suite includes the original nine images plus the display image
per architecture. Independent final acceptance is complete. The display case
explicitly uses host cleanup after capture, not guest
shutdown; the other nine lifecycle contracts remain unchanged.

This scope supplies retained panels and a CPU display path. It does not supply
interactive window policy, keyboard/pointer input, text, IME, clipboard or a
browser, and makes no performance claim.
