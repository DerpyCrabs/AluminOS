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
p99 limit `max(two legacy controls)*1.10+1ms`, zero rejected 400 trials, identical
sources/pins/endpoint and no overlapping jobs. This is not applied retroactively
to input01. Actual first-glyph proof needs a separate future endpoint.

## Input02: prospective rule also fails wheel

The new fixed ordered L/D/L collection used that exact rule declared before
collection in `target/latency-comparison02/precollection-plan.json`. No limit was
changed afterward. All three runs accept 200 keys + 200 wheels, zero rejected;
independent replays pass. Host p50/p99 milliseconds:

| Kind | Legacy1 | Deadline | Legacy2 | Fixed p50 / p99 limits |
|---|---:|---:|---:|---:|
| Key | 113.275 / 121.919 | 114.770 / 127.038 | 112.830 / 121.078 | 125.6025 / 135.1109 |
| Wheel | 12.056 / 20.236 | 14.401 / 27.163 | 11.552 / 21.596 | 14.2616 / 24.7556 |

Key passes this prospective rule; **wheel fails both percentiles**. The original
50ms DOM-marker cap remains failed/unqualified for both policies. No default
promotion, first-glyph or media acceptance follows.

Native phase p50/p99 milliseconds retain every complete matched flush suffix:

| Kind / phase | Legacy1 | Deadline | Legacy2 |
|---|---:|---:|---:|
| Key receipt→paint | 103.630 / 116.617 | 106.699 / 119.925 | 103.634 / 114.420 |
| Key paint→flush | 1.035 / 2.222 | 1.585 / 3.666 | 1.019 / 1.910 |
| Key receipt→flush | 105.090 / 117.897 | 108.494 / 121.992 | 104.823 / 116.176 |
| Wheel receipt→paint | 8.102 / 18.126 | 8.333 / 19.918 | 8.070 / 12.311 |
| Wheel paint→flush | 1.452 / 3.047 | 2.368 / 4.616 | 1.461 / 2.704 |
| Wheel receipt→flush | 9.482 / 19.372 | 10.499 / 21.497 | 9.462 / 14.818 |

These are separate distributions, not additive intervals or cross-clock
subtractions; no unique cause is established. All 1,200 receipts correlate.
The complete source manifests match SHA256
`a4d1bbbaaa8965aef806efd7fe605813ad571816f2054dcc4d277d8b3c2a0c66`,
and declared critical source hashes remain unchanged through collection.
All 78 copied native inputs match across runs, including the same d931 LibWeb
closure/debounce proven above. Normalized QEMU commands and runtime pins match:
one CPU, 8GiB, KVM, 1024×768, same observers and unchanged marker/collector seed 3.
No other jobs overlap collection. All three owned QMP quits acknowledge and
QEMU exits 0 without timeout or recorded fatal; xtask exit 1 is its separate unexercised
Google gate, retained rather than recast as endpoint failure or success.

Raw source/image identities are in `runs.json` and `phase-summary.json` under
`target/latency-comparison02/`, with trials/captures/traces in the referenced
frozen guest directories. `comparison.json`/`comparison-exit.json` record failure;
`*-guest-phases.json`, `phase-replay.log`, `input-equivalence.json` and its log
retain all reductions/receipts. Exact orchestration and offline analysis are
`target/{run_latency_comparison02,analyze_input02,authenticate_input02}.py`.

## Opt-in activity-grace staging

`acpi_host::primary_idle_activity` started as a pure bookkeeping contract. Its
separate `native-primary-idle-activity` feature now adds atomic publication and
one unsuspended, nonempty physical-input hint. A fresh receipt may withhold idle
for at most 16ms and 4,096 fresh checks. Additional inputs within that window
invalidate old receipts but cannot extend expiry or refill its budget. Observing
time without input never creates a window. Input receipts bind an authenticated
source instance and nonwrapping epoch; each is consumed at most once. Expiry
uses owner receipt time, not consumer time or host injection time. Replayed or
older publications cannot restart a window. The previous expiry remains a
watermark: a late batch received inside it cannot extend it after expiry.
Separate eligibility receipts bind the grace instance and accepted generation.
Expiry equality ends the hint; budget exhaustion,
clock regression, timestamp overflow and generation exhaustion never wrap or
manufacture activity. Changed/foreign receipts require a fresh observation.
NoHint/Exhausted remove only this additional veto: the existing complete
scheduler/source/lease/architecture handshake still owns every sleep decision.

Eight pure cases execute in both existing host-module embeddings (16 ARM tests),
passing in `target/idle-activity-contract03.log`. The earlier 10-test checkpoint
remains in `idle-activity-contract02.log`. Reproduce on Spark1 with pinned
Cargo and platform-bin tools, two jobs:
`cargo +nightly-2026-10-26 test --manifest-path tests/architecture/Cargo.toml --lib primary_idle_activity`.
The initial missing-C-toolchain PATH failure remains in `idle-activity-contract01.log`.

`target/idle-activity-negatives01/` retains an exact extracted production-module
control (eight tests pass) and three single-guard mutants. Allowing epoch replay,
using consumer time for expiry, or forgetting the expired window each causes
the corresponding real regression assertion to fail. Sources, compiler/test
commands, logs and full production-source hash are retained in `receipt.json`;
the exact extraction/mutation runner is `target/verify_activity_design.py`.
This is pure-contract evidence, not an atomic-publication or guest qualification.

The owner hook uses an immutable counter capability and a source-bound atomic
channel, with checked odd/even epochs and coherent scalar snapshots. It neither
borrows Host State nor retries a racing publication. Only the admitted foreground
dispatcher mutates grace; freshness is checked before and after timer arm. The
existing sleep lease, permit and architecture checks remain unchanged. Thirty
ARM executions and four guard-removal negatives pass in Spark1's
`target/idle-activity-atomic02.log` and `target/idle-activity-atomic-negatives01/`.

`ALUMINOS_NATIVE_IDLE_POLICY=deadline-activity` explicitly admits this feature
only for the ARM combined profile or ARM input-latency fixture. Legacy, default
and existing deadline selections are unchanged; native timer probes and other
targets reject the new selector. The bounded qualification below measures that
explicit selection. It does not establish the Input02 tail cause or justify
default promotion.

## Activity03: input and CPU qualification

All three predeclared matrices completed sequentially on quiet Spark1 using
frozen source `053ef8dc`, unchanged d931 C++ inputs, one KVM vCPU, 8GiB and
1024×768. Full source-manifest SHA256 is
`d99f99bb80a601ff32b59466f53a417775b608e791b48b910c4e888f2bce3085`.
Per-arm source/native-input/pin admission receipts precede collection; no
affinity changes, memory reruns or glyph collection occurred. The first full
build found the optional CPU-index pattern error; its one-line `Some` fix
passes ARM runtime compilation and image layout verification. Both build logs
remain in `target/idle-activity-build{01,02}/`.

Input03 uses the unchanged DOM marker and fixed L/activity/L order. Each run
accepts 200 keys + 200 wheels with zero rejections; all independent pixel/trace
replays pass. Host p50 / p99 milliseconds:

| Kind | Legacy1 | Activity | Legacy2 | Fixed p50 / p99 limits |
|---|---:|---:|---:|---:|
| Key | 112.228 / 121.201 | 114.240 / 124.775 | 113.118 / 121.891 | 125.4298 / 135.0801 |
| Wheel | 11.952 / 21.266 | 13.357 / 23.321 | 11.267 / 21.101 | 14.1472 / 24.3926 |

All four prospective nonregression checks pass. **The original 50ms DOM-marker
cap remains failed/unqualified for both policies**; Input01/02 failures and the
upstream 100ms textarea debounce are unchanged. This is not first-glyph timing
or evidence that grace uniquely caused the difference from Input02.

The separate interactive CPU matrix uses D/activity/D and the same 400-event
collector, with the read-only startup observer enabled in every arm. Its sole
QMP owner obtains the actual vCPU0 thread before `cont`. Process / vCPU mean
percentages are **11.847 / 9.712**, **13.029 / 11.074**, **12.111 / 9.790**.
The bracket spans first measured injection through last accepted marker flush;
only baseline collector captures occur inside it. Raw 5ms `/proc` samples retain
inner/outer brackets, identity and clock/tick uncertainty. Maximum endpoint slack
is 3.685ms against the predeclared 25ms bound. Conservative candidate upper
bounds, **13.051% / 11.096%**, pass limits **22.078% / 19.757%** computed from
the worse deadline control's lower bound plus 10 percentage points.

The final no-input L/activity/L matrix passes all three 8s-settle/20s-measure
states with fresh, identical four-file fixture data. Activity process / vCPU
percentages are **8.949 / 8.899**, **9.499 / 9.549**, **9.499 / 9.449** for
one/two/restored-one apps. Both legacy controls remain about 99.94–100.04%.
Every process/vCPU state passes the ≥50% reduction requirement. All three
physical selection/restore sequences, actual view retirement, pixel/overlay
replays and QEMU exit0 pass; readable two-app and restored-one captures were
inspected. This is bounded CPU qualification, not extended workspace stability
or media acceptance.

Raw plans, image/run indices, traces, all captures and source manifests:
`target/latency-comparison03/`, `target/interactive-cpu03/` and
`target/idle-comparison03/` (`runs.json`; combined images in `boots.json`).
The six input/cost runs acknowledge owned QMP quit; their xtask exit1 retains
the separate unexercised Google diagnostic gate. Independent cost replay and
raw hashes are in `target/interactive-cpu03-review01/`; lifecycle and lossless
capture-conversion receipts are in `target/qualification03-review/`. All owned
VMs/backends are stopped. Input01/02 and memory04 remain unchanged; no default,
allocator, full-media, first-glyph or Linux-relative promotion follows.

Replay cost evidence with
`python3 -B tests/input-latency/replay_cpu_cost.py target/interactive-cpu03 target/NEW-CPU-REPLAY`.
Eight cost-oracle controls pass in `target/cpu-cost-controls02.log`; reproduce
with `python3 -B tests/input-latency/test_cpu_cost.py`. The original exact
matrix drivers remain under ignored `target/run_latency_comparison03.py` and
`target/cpu-cost-stage/run_{cpu,noinput}03.py`; use fresh output directories.

## Remaining default-admission gates

At Activity03 source053, the valid `IdleReadiness::Quiescent { next_deadline: None }`
path returned `Error::MissingDeadline` in `primary_idle::try_once`; the browser
dispatcher's `require` treated it as fatal. Legacy explicitly keeps bounded
foreground service alive without a deadline. Finite-timer03 qualification
cannot cover that ordinary state. Before default activation, separately review
a no-new-sleep-authority fallback (parent-owned followup) and exercise no-deadline→runnable/IRQ/rearm
transitions without fabricated periodic deadlines or callback changes.

The original 50ms DOM-marker gate remains failed; the unchanged 100ms textarea
debounce cannot be tuned away. First-visible-glyph timing needs its separate
unchanged-fixture/actual-glyph endpoint. A single passing nonregression triplet
does not establish a universal latency bound or justify pooling failed runs.

The new JS-initialized presentation runtime and reserve composition still need
their own full workload acceptance ([Memory05](../desktop-ux/MEMORY05.md)).
Memory05 deliberately uses legacy idle; it cannot promote activity idle.
Current-runtime combined activity qualification must also preserve input while
PCM advances, pause/resume/replay, full source extent/waveform and rendered
Ended, cancel→audio retirement→FIFO/closed→fresh reopen, and actual video output.
Retain silent-gap results against the worse control plus one 10ms PCM period,
the 1s visible-progress watchdog, and supported→small-mode suspension→same-size
recovery/close with the existing 3s budget. Normal observer-disabled behavior,
ownership completion and matched delivered work must pass; CPU savings alone
cannot qualify them. None of these results establishes Linux superiority.

## Reproduction

The later event-only fallback fixes a separate normal-state correctness defect:
`Quiescent { next_deadline: None }` uses the existing bounded 50µs polling delay
instead of a terminal `MissingDeadline`. It acquires no timer lease, mask or WFI
permit. Foreground dispatch and fresh scheduler readiness remain with the caller.
The finite-deadline and activity-veto paths are unchanged. This is not an idle
CPU improvement for event-only waits or a default-promotion claim.

`tests/desktop-media/test_primary_idle_handoff.py` executes the production function
in deadline and activity configurations: 17 cases cover no-deadline polling,
pending runnable wake, stale IRQ, changed readiness, post-arm veto and ordinary
permit retirement. The old source fails both no-deadline cases; raw compiler and
test files are retained under parent Spark2 `target/primary-idle-handoff/`, with
red/green summaries in `artifacts/primary-idle-no-deadline-{red02,green01}.log`.
The standalone native probe also begins with an event-only wait, explicitly
woken by the foreground scheduler after eight bounded polls; it must return
`Woken` with zero WFI attempts before the existing 7,000 timed waits.

That actual one-CPU/512MiB ARM KVM probe passes in the parent's
`AluminOS-parent-idle-event-20261101` tree. Invocation
`target/xtask/logs/run-1793491504668384897-422878` records the explicit wake
after eight polls with zero WFI, all 7,000 correct timed outcomes, and owned
exit 0 without timeout. Independent `primary_idle_oracle.py check --policy deadline`
accepts the lifecycle, raw samples and frozen sources (`artifacts/event-probe-replay01.json`).
The only QMP commands are capabilities and cont; the wake is an explicit
foreground scheduler operation, not a claimed physical device IRQ. This is a
correctness check, not a new matched timing acceptance: p99 for the 10ms and
16ms classes exceeds 1ms. Those distributions remain in the raw log; earlier
matched timing and activity CPU/input results are unchanged.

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
