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
- Current stamped-source CPU02 now passes the same ordered legacy/deadline/
  legacy qualification. Independent raw process/QMP, exact-tail body/overlay,
  physical selection/restore, real app4 retirement and teardown replays pass;
  the populated current selected Library scanout was inspected. VCPU percentages
  for one/two/restored-one app states are **8.30/12.50/7.80%**, versus both legacy
  controls at **99.94–100.04%**. Process percentages are **8.35/12.50/7.85%**.
  Both process and vCPU meet the predeclared ≥50% reduction in every state.
  Raw runs: `idle-comparison02/{legacy1,deadline1,legacy2}/`; independent reducers:
  `idle-review02/`, including `comparison.json`. All six critical runtime,
  scheduler, timer and IRQ source hashes match across policies and coordinator
  main `8016e0f1`; the parent independently replayed all three directories.

CPU02 uses the same full source manifest in both policy builds:
`f95ca811b8c02c0baf915158d1f321d818b13e62dcb6f8b40630a65ed829030c`.
Its exact frozen image sources are `xtask/logs/run-1793479522141624829-1849966/`
(legacy) and `xtask/logs/run-1793479571995586431-1853937/` (deadline), each with
`source/` and `source-manifest.json`. Kernel SHA256 respectively:
`c7ad6dd75c50535f79fc29b3d8061f3c3e267337bce24258cebeaafe4eb29643` and
`ab03499c77a8cc3c9aa52fb05950e4d09ce371a96bb051ea73766c78cd5fd813`.
The copied normal four-file backend/frontend, pins, observer settings and
one-CPU8GiB1024×768 geometry are identical. No builds, monitor commands, input
or captures overlap the 20-second host sampling intervals. Timer callbacks keep
progressing; candidate native counters record zero legacy stalls. GC, TCP/SSE,
load and callback-count differences remain raw confounds rather than corrections.

The final source still needs successful input-latency/media qualification,
including actual stale IRQ/rearm coverage. The existing probes
establish real timer wake and pure stale-permit/lease contracts, not arbitrary
hardware corruption. Native timing variability, GC/SSE/load differences and
sampling windows remain visible. No default promotion, full media/video or
overall desktop acceptance follows from this checkpoint.

## Input01: failed DOM-marker qualification

The fixed unchanged 400-trial legacy/deadline/legacy collection completed with
200 accepted keys and 200 wheels per run, zero rejections. Both policies fail
the original **50ms DOM-marker cap**; the deadline policy remains unqualified.
Host p50/p99 milliseconds, in legacy1/deadline/legacy2 order:

| Kind | Legacy1 | Deadline | Legacy2 |
|---|---:|---:|---:|
| Key | 112.715 / 121.357 | 114.863 / 127.351 | 113.997 / 121.075 |
| Wheel | 12.349 / 19.738 | 14.302 / 26.001 | 12.284 / 20.014 |

Native phase p50/p99 milliseconds use each complete matched paint/flush suffix;
all 1,200 receipts correlate. Quantiles are separate, not additive:

| Kind / phase | Legacy1 | Deadline | Legacy2 |
|---|---:|---:|---:|
| Key receipt→paint | 103.647 / 114.421 | 106.422 / 119.279 | 103.675 / 114.385 |
| Key paint→flush | 1.047 / 1.948 | 1.569 / 2.957 | 1.002 / 2.188 |
| Key receipt→flush | 105.060 / 116.381 | 108.325 / 120.890 | 105.169 / 116.543 |
| Wheel receipt→paint | 8.121 / 12.397 | 8.435 / 20.072 | 8.137 / 18.156 |
| Wheel paint→flush | 1.380 / 1.820 | 2.438 / 5.392 | 1.456 / 3.061 |
| Wheel receipt→flush | 9.431 / 13.655 | 11.110 / 24.491 | 9.477 / 19.531 |

Added tails occur both before and after paint; these traces do not establish a
unique hardware cause. The pinned textarea source explicitly restarts a 100ms
user-pause timer before queuing DOM input. Authenticated source SHA256 is
`f813027b8edcccebfe99e9674850ef0d48cc3654110b7b63ba17166599f04b2b`;
the actual archive member SHA256 is
`5ae9119eaced02412649e77fd5259bf40a5b23a0ae2c6f9308b3e80a253ecaee`.
Its disassembly passes immediate100 to `Core::Timer::restart(int)`. All three
actual LibWeb archives match the d931 prepared closure. This explains the
endpoint's debounce, not a first-visible-glyph measurement or a cap exception.
Neither engine timer nor fixture was changed.

Raw source manifests, trials, traces, captures and independent replays remain in
`target/latency-comparison01/`, including `runs.json`, `phase-summary.json` and
the three `*-guest-phases.json`; source/object proof is
`target/textarea-source02/`. The initial objdump loader failure remains in
`target/textarea-source01/`. Collector/replay exit0 does not make the failed
50ms gate pass; xtask exit1 also retains its separate unexercised Google gate.

A separate prospective collection may use the predeclared per-kind p50 **and**
p99 limit `max(two legacy controls)*1.10+1ms`, zero rejected400 trials, identical
sources/pins/endpoint and no overlapping jobs. This is not applied retroactively
to input01. Actual first-glyph proof needs a separate future endpoint.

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
