# Opt-in native idle observations

`ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS=1` selects
`test-browser-idle-counters` only for explicit ARM BrowserDesktopMedia. Unset or0
keeps observers disabled. Unknown values, other cases and other targets reject
before provisioning. The closed1CPU8GiB profile, normalv6 object, original77
inputs, frontend, private QEMU/slirp and host endpoint remain unchanged.
The remote wrapper forwards the selector literally; the same closed validator
owns admission. ARM forwarding controls cover unset,0,1 and malformed literal
values without inheriting them from the parent environment or executing text.

With the existing explicit combined-profile environment on the allocated ARM
runner, build/run via:

```
ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS=1 \
  cargo +nightly-2026-10-26 xtask run --target aarch64 \
  --case browser-desktop-media --timeout 8
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/run_idle.py \
  CLOSED_BOOT_DIRECTORY artifacts/platform/idle-diagnostic --seconds 20 --settle 8
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/idle_diagnostic.py \
  artifacts/platform/idle-diagnostic
```

The short bootstrap produces the closed launch directory and intentionally
returns the existing full-case-unverified result. It is not the matched guest
qualification. The helper performs the real input/selection/retirement phases
and the strengthened raw-proc/QMP-identity replay. Original uninstrumented03
and all failed/earlier diagnostic builds/runs remain preserved separately.

The pure counter module is tested through the existing native executor package:

```
cargo +nightly-2026-10-26 test --manifest-path services/executor/Cargo.toml
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/test_idle_diagnostic.py
```

The Python protocol controls are registered in normal xtask host checks. Scalar
fixtures and host scheduler contracts are correctness controls, not guest
performance data. No new unsafe site or budget increase is introduced.

## Contract and limits

Executor observers are default-false and execute after the executor's own
metadata/mask guards have ended. They receive owned Copy scalars, never capture
payloads. The implementation uses fixed atomic counters, no allocation,
scheduling, foreign calls, queueing or per-callback logging. It retains timer
metadata only when existing timer tracing or this diagnostic needs it; the
foreign Task layout and all queue ordering/ownership rules are unchanged.

Selected immediate/native/timer callbacks and cancel/quit retirement are
distinct. Native means the executor's reserved native-completion admission
quota, not all native code or native application work. A timer cancelled before
execution is never counted as fired.
Publication counters count requests/accepted queue publications; a cancel
request for an already consumed token is not proof of a cancelled capture.
Callback nanoseconds exclude its destructor but may include nested work/waits;
summed callback durations are not exclusive CPU time. Timer lateness sums may
overlap. Native source publications are generic, not invented HTTP/input labels.

Owner wait observations distinguish input-ready early return, actual wait-call
entry/return, native elapsed time and genuine Changed/Woken/TimedOut results.
None establishes successful scheduler parking, hardware wake attribution or
host descheduling. Requested and effective deadline buckets remain separate,
including the existing10ms noninterrupt-input fallback. The actual closed
nonSMP profile does not execute the IRQ prepare-wait branch or SMP HTTP worker.

Primary observations retain real scheduler Budget/Idle returns. Actual calls to
the existing nonSMP `stall_us(50)` and their native elapsed time are counted
independently; an Idle return is not multiplied by50µs. No stall policy changes.
The active-profile correction is recorded separately in IDLE-COUNTERS.md.

One bounded `native-idle version=1` line is reported by the primary dispatcher
at most once per native second, outside service/queue/mask borrows. Terminal
handling precedes diagnostic Host access. Sequence/timestamp, sticky overflow
and dropped=0 describe the fixed scalar store, not a lossy trace buffer.
Concurrent producer snapshots are not globally atomic. Counter overflow,
regression, dropped/missing/duplicate fields and over-rate/out-of-order records
invalidate qualification. Snapshot-anchored deltas are coarse native windows,
not exactly the host-proc sampling boundaries.

The closed nonSMP profile reports `smp=false arch-idle-available=false`; no fake
zero spin/WFI values are emitted. Those existing counters are formatted only if
the corresponding SMP code is actually compiled. This selector does not enable
SMP. Reporting overhead is part of the explicitly diagnostic image.

Native wait time, legacy stall time, callback time, host process/vCPU CPU time
and native snapshot time have different scopes and can overlap. Network/SSE
timeouts, GC and host load remain confounds. The data supports no timer-count
attribution, Linux-relative claim, video acceptance or new idle policy by itself.


## Final Spark1 diagnostic checkpoint

Dedicated root: `/home/crab/Projects/AluminOS-platform-d72254c1`.
Source implementation:12b11bd; actual final matched data:
`artifacts/platform/idle-diagnostic02/`. Closed boot:
`target/xtask/logs/run-1793421330902986012-947199/aarch64-browser-desktop-media-1793421376961259252-947199`.
All8 frozen counter/owner/dispatcher/feature sources match the implementation.
All3 actual input pairs and9 exact-tail captures pass:6 fresh target-body
matches and3 explicitly unqualified RGB baselines, with latest overlay/Page
viewport checks. Second-app collection/FIFO/removal, strengthened raw-proc/QMP identity replay
and ordered quit/exit0 pass. No measurement-time monitor command occurs.

| Phase | vCPU CPU | Native snapshot window | Actual legacy calls | Legacy elapsed | Owner wait-call elapsed |
| --- | --- | --- | --- | --- | --- |
| A1: view3 | 99.793% | 20.000522s | 375207 | 18.788163s | 19.104769s |
| B: views3,4 | 99.940% | 20.000771s | 367943 | 18.422562s | 18.680710s |
| A2: view3 | 99.989% | 20.000449s | 373948 | 18.725312s | 18.976318s |

Host-proc intervals are20.001–20.003s, distinct from the snapshot windows.
Native polls are13411/18788/16593; selected timers10053/15180/13032; actual
wait returns3358/3604/3561, all TimedOut within these intervals. Counter results
Changed/Woken also occur during interactive setup, not the measured phases.
Logged presentation/copy work is zero inside all three phases.

The actual50µs legacy call's elapsed observation occupies much of each native
window while host vCPU accounting stays saturated. This supports investigating
that active dispatcher idle path. It does not measure exclusive host CPU per
call or actual parked time, and does not implicate the unavailable SMP5ms path.
Per-view timer/render cost remains unisolated. Established fixture TCP states
change2→2,3→1,0→0; B includes2 timeouts and1 GC, A2 includes1 GC. Host one-minute
load drifts0.35→0.84. No new HTTP response headers occur during measurement.
These network/GC/load differences remain confounds, not an adjusted score.

Diagnostic01 is retained as earlier scoped positive data. Self-review found its
new timestamp access before the terminal guard; a new ARM source-order control
fails that source and passes the correction. Final02 uses the corrected source.
No uninstrumented03 guest repeat occurred. Separate disabled **build-only**
control selects0, emits no enabled counter protocol in the actual kernel and
launches no VM. Its kernelSHA256 is
`442aec4db6fbb7c1eeb7f0729074fc47898c08370fe4bd88f3c61eec35ff9d31`;
enabled02 kernel is
`900f21fca3ed6d0ec02b4a54139836c9b4f723b1cf71e0bbf1f20544543c7f68`.

Final raw anchors: result
`2a9171a5abad54fe92ed009ab036e258bfa3e6dc64903255bbe06ea60cd1d8b1`,
serial`080dc0edd4225fde9a52c20a180daaa7eabd9949efe94c8b3c8357d5fc146aee`,
QMP`c619925be9cb90d139f2b73ccd6fe0a81881a35974d33beb8067b49649a72df8`.
The independent replay retains the eight source hashes and verifies the enabled
protocol in the actual kernel. It reports current-source mismatches explicitly;
historical data does not establish acceptance of a newer implementation.

The next policy proposal must preserve genuine deadlines, event delivery and
owner lifetime, and separately qualify any replacement for legacy busy idle.
No such policy, shared refresh change or threshold change is implemented here.
Video and full-case acceptance remain false.


Full `cargo +nightly-2026-10-26 xtask host-test --target aarch64` passes on
Spark1, including the registered9 raw-idle and5 diagnostic controls. The native
executor's19 tests and the scheduler's16 tests pass on ARM; the default-disabled
backend executes real timers and rejects any observer call. Separate mutation
reds cover forced default hooks, cancelled-as-fired classification and permissive
selection; restored controls pass. The actual wrong-case xtask selector rejects
before VM creation. An actual02 serial overflow mutation leaves ordinary
CPU/pixel replay green but is rejected by the counter qualifier; its separate
copy and rejection remain under `artifacts/platform/idle-diagnostic-controls02/`.
The raw original02 and uninstrumented03 are unchanged.

Parent review independently passes ARM executor/scheduler, selector, raw/protocol
and forwarding controls plus the enabled bare-kernel build. A fresh verifier
copy replays actual02's raw process/QMP identity, nine captures, real retirement
and scalar intervals on Spark1; all eight frozen native sources match the reviewed
implementation. Later integrated layout/source differences are explicitly
reported rather than attributed to that image. Both actual kernel hashes above
and enabled/disabled protocol membership were independently rechecked. Review
data: ignored target/parallel-arm-integration/idle-counter-review/.
