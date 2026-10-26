# Memory foundation integration evidence — 2026-10-26

Author integration record, not independent approval or takeover acceptance.
The generic memory crate has no kernel consumer. The guest change is read-only
inherited-state diagnostics plus explicit page-aligned linked section boundaries.
No hack is removed and no milestone is advanced.

## Final normal matrix

`./scripts/remote.sh test --target all` returned **0**. Both runner source
manifests have SHA-256
`35ec2494f6ff329603b2908d08f040cdcc9c478505892a166612c0855e80e267`.
The harness retained the immutable source, image hashes, build command and tool
provenance remotely. Local evidence excludes build/source/VARS as documented.

- ARM/KVM: spark-3 `~/Projects/AluminOS-runs/run.JN3upABL/target/xtask/logs/run-1793010301485980748-733511/`.
  Pass `aarch64-Pass-1793010303191766606-733511`, Fail `aarch64-Fail-1793010309478252307-733511`.
  Both process exits 0, exactly one QMP guest-shutdown, matching serial verdict.
- x86/TCG: spark-2 `~/Projects/AluminOS-runs/run.SygMGScI/target/xtask/logs/run-1793010321235152644-103038/`.
  Pass `x86_64-Pass-1793010322952051995-103038`, Fail `x86_64-Fail-1793010327342846383-103038`.
  Process exits 33/35 respectively, matching serial verdicts, no timeout.

Local copies are under `target/remote-evidence/spark-3/run.JN3upABL/logs/` and
`target/remote-evidence/spark-2/run.SygMGScI/logs/`. Both normal invocations ran
all host suites and policy tests before guest builds. Memory coverage: 3 address,
3 boot-manifest, 6 production encoder, 5 alias/manifest and 13 synthetic builder
runtime tests, plus 2 compile-fail doctests. Existing ACPI/serial/harness and
26 policy regression methods passed. The existing opt-in QMP timeout smoke is
still ignored in the ordinary host suite; no claim of its rerun is made.

Every pass/fail image passed the actual ELF layout checker before packaging.
Every guest passed `scripts/test-boot-state.py` automatically after serial/exit
classification. The checker proves evidence presence, not hardware support.
See `2026-10-26-boot-state.md` for actual register interpretation and limitations.

## Failed attempts retained

The first integration attempt overlapped the builder's red-test stage and failed
both host phases on a missing tables module (run.8MpXf000/run.e70k8x0s). No guest
was run; this did not justify changing the tests.

The next matrix passed ARM but failed the x86 ELF check before boot:
run.msFB5S2v on spark-3, run.UtKXlXxx on spark-2. The new diagnostic generated a
16-byte orphan `.got` at `0xffffffff80001000`, after the requests boundary and
before text, moving text to `0xffffffff80001010`. The checker correctly rejected
coverage/alignment. Both linker scripts now explicitly place `.got`/`.got.*`
inside data; the final complete matrix above proves that fix and preserves the
checker. This was deterministic and required no flaky-failure record/replay.

## Remaining acceptance boundary

These results do not prove owned storage, register-state validation, active-tree
replacement, permission-fault behavior, UART/firmware ownership, recovery,
performance against Linux, desktop or Ladybird. The full goal and every M1 hack
expiry remain unchanged. Final documentation/audit records added after this run
are not part of its exact source hash; runtime-source changes require new checks.
