# Focused timer runtime review — 2026-10-26

**Disposition: conditional source approval of the invariant-TSC QEMU candidate; scoped ARM timer/display evidence accepted. No source blocker found for the x86 rerun. AluminOS x86 timer guest acceptance remains pending.**

This review extends the bounded approvals in `2026-10-26-qemu-deadline.md`,
`2026-10-26-timer-integration-source.md` and `2026-10-26-interrupt-source{,-r2}.md`.
It does not reopen their ownership contracts or accept the whole platform goal.
Only this audit was written. No builds, tests, VMs, agents or commits were run.
Checks here were read-only source/log inspection, checksum comparisons and
remote artifact inspection on Spark2.

## Candidate source and invariant semantics

Patch 0003 adds the invariant bit and ensures the extended leaf is reachable
inside the existing admitted opt-in realization block. Immediately preceding
checks still require system TCG, Nehalem-v1, pc-q35-8.2, one maximum vCPU,
xAPIC, the deadline feature and exactly the supported frequency; existing
icount/replay, migration and conflicting feature exclusions remain intact.
The subsequent filter admits only `CPUID_APM_INVTSC`, only for
`FEAT_8000_0007_EDX`, and only with system TCG plus `tcg_tsc_deadline`.
It does not broaden the default TCG supported-feature mask or change KVM/HVF
filtering. The generated candidate `target/i386/cpu.c` was read on Spark2;
its diff from the original contains exactly the two production hunks in 0003.

The advertisement is justified for this admitted virtual machine. The existing
clock is `QEMU_CLOCK_VIRTUAL` nanoseconds plus the unsigned epoch: its 1 GHz
rate does not depend on guest P/C/T states or execution versus HLT. RDTSC,
RDTSCP, TSC MSR reads and deadline comparison retain the previously reviewed
common timebase. Explicit TSC writes change the epoch, not that rate; invariant
advertisement is not a promise to forbid privileged epoch writes. Host pause
freezes the virtual machine's clock and timer together and is not guest CPU
idle. This approval makes no claim of wall-clock continuity through host pause,
migration support, or physical-CPU performance equivalence. The kernel's
separate stable-epoch/no-external-adjustment contract still applies.

No kernel predicate was weakened: `arch/x86_64/time.rs` still requires TSC,
deadline, extended-leaf availability, invariant TSC and valid CPUID.15 operands.
Its SHA-256 remains
`20ed552733f99f004fb0b91b93a4b398492d19e5dc804f8a550785fa42fe71fd`.

## Frozen artifact and saved host evidence

Independent remote hashing confirms:

- Candidate: `spark-2:/home/crab/qemu-tsc-deadline-invtsc/build/qemu-system-x86_64`,
  SHA-256 `f5f28341bb7568b85560769796d3ac19b8e978c60f3eae2b0e8e321e10e3745d`.
- Original: `/home/crab/qemu-tsc-deadline/build/qemu-system-x86_64` on that runner,
  still `655a63746d92c64a1881969bdcc0ad87e59e8018af6310fda091664ab339389f`.
- Patch 0003: `5f60d041e065fda464cd06f74261d6afef1f3ae7630f267ef7d075b8d4438031`.

Original patches 0001/0002 and `proof/` have no working-tree diff. All 14 package
and 30 `proof-invtsc` checksum entries match. A recursive read-only comparison
of the original and candidate private `pc-bios` directories found no differences.
The current harness selects the candidate default root and binary pin while
retaining ROM-manifest pin
`ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`.
Its existing copy/hash/freeze and `-L` resource selection remain the integration
conditions; this is not a new reproducible-build claim.

Saved capability logs show extended maximum `80000008` in both binaries and
EDX `00000000` on the frozen baseline versus `00000100` on the candidate.
The same capability guest fails on the former and reaches `CAPABILITY CONTRACT
PASS` on the latter. Debug-exit status 1 is the successful guest convention,
not an ordinary shell success code. The candidate's focused records include
frequency/HPET coherence, HLT delivery, cancel/rearm, masking/EOI, mode/TSC
writes, countdown, feature-off, RDTSCP, pause, reset/INIT and rejection checks.
The retained qtest record passes both cases. These are inspected prior results,
not reviewer reruns; the prior INIT-retention measurement limitation remains.

`proof-invtsc/linux-artifacts.sha256` pins the same candidate binary.
`linux.log` records `lapic-deadline`, LOC increasing from 2810 to 2860,
`LINUX LAPIC-DEADLINE SLEEP PASS` and powerdown. This supports the host facility
under its saved Linux fixture, not AluminOS acceptance under OVMF.

## ARM evidence and source identity

Read the actual copied records under
`target/remote-evidence/spark-3/timer.2AosPjkG/logs/run-1793028354450853306-3997328/`.
The `aarch64-display-1793028365204760388-3997328` serial transcript orders
MAPPINGS, TIMER, DISPLAY and TEST PASS. TIMER reports frequency 1000000000,
first=1, cancelled=1, second=2 and cancel-ticks=20000000. The previously reviewed
source makes these markers conditional on real delivery, quiet cancellation
and rearm observations. QMP records successful screendump, host quit, matching
quit acknowledgement and `host-qmp-quit` shutdown. The saved display checker
reports seven exact RGB samples at 1024×768; result records exit 0, no timeout,
checked screenshot and `Ok(Pass)`. Host result is `Ok(())`, and the session
contains a passing source-policy result. This accepts the bounded ARM timer
exercise and subsequent display completion represented by that snapshot.

Both actual guest snapshots' invocation and case manifests (four manifests)
match current bytes for the shared platform, both interrupt and time modules,
both IRQ boot facades, `kernel/src/main.rs`, timer verifier, both relocated
`interrupt_host.rs` files and shared test/module wiring. The production hashes
retain the prior source approvals; in particular the actual main is the
reviewed explicit diagnostic/failure branch, resolving the older link
snapshot's main-identity limitation. This is scoped identity, not a claim that
the entire concurrent checkout equals the projected guest snapshots.

The saved policy RED identifies architecture dispatch in the shared test file;
the corrected log is GREEN. Source inspection confirms dispatch now resides
under `arch/{aarch64,x86_64}/interrupt_host.rs`, imported by the test crate;
shared arithmetic/source checks remain shared. The retained focused host log
passes all eleven tests. This relocation supplies no new hardware evidence and
does not relax production checks or the policy gate.

## Remaining acceptance boundary

The existing x86 snapshot `timer.OmzA4qKj` correctly reports
`IRQ failure=Timer(Unsupported)` and TEST FAIL, exits 35, and has neither a
checked screenshot nor an acknowledged display quit. Its result rejects the
case. It cannot count as successful timer acceptance. The missing invariant
bit is directly reproduced by the capability RED above.

Proceed with the parent-owned x86 rerun using the exact candidate binary and
unchanged ROM pin. Approval remains conditional on that actual AluminOS guest
demonstrating delivery/cancellation/rearm and post-handoff display completion
through the existing evidence gates. No substitute timer, weakened kernel
predicate, new hardening requirement, SCI/input/MSI-X/LPI acceptance or whole-M1
claim follows from this review.
