# Opt-in primary idle handoff checkpoint

Default policy remains `legacy`. `ALUMINOS_NATIVE_IDLE_POLICY=deadline` admits
only ARM combined desktop/media, the separate BrowserGpu input-latency fixture,
or the 512MiB one-CPU native probe. Invalid selectors/cases reject before build
provisioning. It changes no engine task/microtask, presentation or DMA ownership.

The dispatcher keeps its immediate terminal guard and captures IRQ observations
before normal foreground drain. Local scheduler rescans include all configured
waiters. The retained Runtime arms the true earliest deadline under an affine
local mask; fresh scheduler/source checks precede WFI. No mutable Host, Runtime,
Core, Console or queue borrow spans the wait. Restoration runs counter-only IRQ
entry before explicit timer-lease cleanup and normal foreground dispatch.

Host leases validate owner plus nonwrapping generation. Architecture permits
separately validate the permanent timer's live arm generation, enabled/unmasked
CNTP control and actual programmed compare immediately before one WFI attempt.
Every ordinary arm/replacement/cancel invalidates old permits. Skipping a mask
does not make a retained permit valid after its lease is cancelled. Stale values
cannot consume a newer arm. Errors stop with uncertain owners retained.

## Verified scope and retained results

All output below is on Spark1 in
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/`.

- Scheduler: 17 tests; architecture: 170 library tests plus existing integration
  targets; selector: six tests plus one existing ignored case; three mock remote
  forwarding controls; two raw-sample/timing-oracle controls; source policy pass.
- Final stamped-permit native probe: `probe-stamped01.log`, frozen invocation
  `xtask/logs/run-1793479235356291459-1835319/`. All 7,000 genuine waits finish
  once without early/wrong outcomes, across 0/50µs/200µs/1/5/10/16ms classes.
  Nonzero classes actually execute WFI. Raw per-wait samples and normal guest
  shutdown are retained. QMP sends only capabilities/cont; no watchdog rescue.
- Earlier matched native legacy/deadline/legacy controls pass the predeclared
  timing reducer in `probe-comparison01.json`. Initial probe02 timeout and
  probe03 priority-admission failure remain; probe04's 10ms p99 of 1.123ms and
  affine01's 1.078ms illustrate timing variability and remain unqualified.
- The **earlier, pre-stamp** browser checkpoint in `idle-comparison01/` passes
  raw process/QMP identity, exact-tail pixels, three physical selection/restore
  pairs, app retirement and owned teardown. Both legacy controls use about
  99.9% vCPU in every 20-second phase. Deadline uses 8.55/12.75/9.90% across
  one/two/restored-one app states, with zero legacy stalls and continuing timer
  callbacks. Raw/protocol replays are in `idle-review01/`; the populated selected
  Library scanout was inspected. This measures that frozen prototype, not the
  final stamped source or a per-view/Linux-relative CPU ranking.

The final source still needs matched current-source CPU/input-latency/media
qualification, including actual stale IRQ/rearm coverage. The existing probes
establish real timer wake and pure stale-permit/lease contracts, not arbitrary
hardware corruption. Native timing variability, GC/SSE/load differences and
sampling windows remain visible. No default promotion, full media/video or
overall desktop acceptance follows from this checkpoint.

## Reproduction

Run only on the assigned ARM runner, with existing pinned tools and two jobs:

```sh
cargo +nightly-2026-10-26 test --manifest-path tests/architecture/Cargo.toml
cargo +nightly-2026-10-26 test -p xtask --test desktop_media
python3 -B tests/desktop-media/test_primary_idle.py
ALUMINOS_NATIVE_IDLE_POLICY=deadline cargo +nightly-2026-10-26 xtask run \
  --target aarch64 --case primary-idle --timeout 90
python3 -B tests/desktop-media/primary_idle_oracle.py check RUN --policy deadline
python3 -B tests/desktop-media/primary_idle_oracle.py compare LEGACY1 DEADLINE LEGACY2
```

The combined-profile environment and immutable fixture contract remain in
[IDLE-HANDOFF.md](IDLE-HANDOFF.md) and [IDLE-DIAGNOSTIC.md](IDLE-DIAGNOSTIC.md).
Never reuse output directories, writable VARS or source snapshots across runs.
