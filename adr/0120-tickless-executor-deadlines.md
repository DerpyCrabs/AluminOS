# ADR 0120: exact executor deadlines and measured idle policy

Status: implemented and measured on Spark3 ARM/KVM; no default artifact promotion.
Hard real-time bounds and other hardware remain outside this evidence.

Extends [0019](0019-interrupt-timer.md), [0034](0034-cooperative-native-threads.md),
[0096](0096-native-executor.md) and [0115](0115-arm-smp-scheduler.md).

## Decision

The native executor stores absolute monotonic nanosecond deadlines. Its native
backend supplies the genuine counter time and passes the exact earliest queue
deadline into ExecutorWake and the fixed-home scheduler. Relative millisecond
calls convert the duration once and add it to the current nanosecond timestamp;
they no longer discard the arm timestamp's sub-millisecond phase. An additive
owner-only enqueue_at_ns entry point admits absolute native deadlines without
changing the foreign task/capture ABI. Legacy adapters retain explicit fallback
clock and wait methods; they do not promise sub-millisecond resolution.

ARM idle uses the scheduler's earliest deadline, rounds only upward to an
architectural counter tick, and programs CNTP_CVAL. A due deadline returns to
dispatch immediately. No deadline means cancel the local compare and wait for
an actual interrupt, rather than invent a 1 ms bootstrap or 10 ms AP deadline.
Timer rearm remains independent of interrupt EOI. No counter advancement, host
KVM parameter change, preemption or task migration is introduced.

The local IRQ mask covers the notification epoch/device-observation recheck and
compare programming through WFI. A pending IRQ can wake masked WFI; restoration
executes only the existing bounded counter handlers. Producers publish work and
the destination epoch before SGI. An owner must never wait on another CPU's
scheduler. Stop/join uses the existing explicit home notifications.

The finite AP timer/SGI startup self-test completes before dispatcher timer
ownership begins. A no-deadline dispatcher may cancel its compare immediately;
bootstrap qualification must not rely on an accidental later idle tick. The
rejected first tickless run and successful corrected rerun retain this evidence.

Browser input still requires a 10 ms service poll. This is an explicit owner
wait deadline, capped by any earlier executor timer, not an architecture idle
tick. Removing it requires independently proving delivery from all input sources.
Protocol-owned network deadlines likewise remain application service policy.

The measured candidate retains `SHORT_DEADLINE_SPIN_NS = 5_000_000`, the
largest measured deadline class. Exact timer programming precedes the spin;
the real IRQ mask is restored so timer/device/SGI handlers remain live. Polling
ends at the genuine counter target or a changed wake/device observation. Longer
and indefinite waits use WFI. The [latency tables](../tests/runtime-performance/deadlines/latency.md)
record the selection: 5 ms p99 lateness falls from 824.896 to 1.616 µs, at
623.590 seconds of CPU0 spin time in the 628-second probe. This is a latency-first
tradeoff, not an energy optimization or a proven global optimum. Host scheduling
can still produce outliers. Calibration is scoped to the recorded Spark3 ARM/KVM
configuration; other hardware/host policies require new evidence. Browser promotion
remains gated on both final scores.

## Measurement contract

A dedicated smp-deadlines image runs the real native executor on CPU0 and a real
producer task on CPU1, with authentic Host, Homes, ExecutorWake and dispatcher
stacks. It needs at least two admitted CPUs; the measured profile uses four
vCPUs pinned to host cores 5/6/7/8 and helper core 9, matching the existing browser
comparison placement. The microbenchmark uses the non-browser 512 MiB profile;
this is disclosed, not claimed identical to the 8 GiB browser image.

Each of 0/50/200/1000/5000 microsecond deadline classes contains 100,000 callbacks.
Arm-to-callback duration and nonnegative deadline-to-callback lateness are distinct
measurements. Quantiles use nearest ranks 50,000 and 99,000; maxima and lateness
sums retain outliers. Arrays are sorted outside each measured class. The callback
checks CPU0 and the genuine owner identity. Early dispatch is fatal.

A further 100,000 remote enqueue-to-callback samples require the owner's wait
publication and a new idle entry before publication. The epoch/registration
protocol remains responsible for correctness when the sender races WFI entry;
the idle counter is not proof that the host has already descheduled the vCPU.
The producer parks during timer classes. Wake measurements include enqueue,
notification, idle return and owner dispatch, not just SGI hardware delivery.

The baseline adds the nanosecond benchmark API while preserving existing browser
timer semantics and idle behavior (explicitly authorized by the user). Retained
source snapshots distinguish that instrumentation from the later policy changes.
All measurements use real ARM/KVM; host unit-test clocks are contract fixtures
and never performance evidence.

WFI counters record entries/returns, elapsed guest time, positive deadline
lateness at the return observation, and observed timer/SGI delivery. Timer and
SGI can both be pending; these categories are not mutually exclusive. Guest
observations cannot separate host scheduling from KVM exit/entry overhead.
Reported maxima are empirical, not a hard real-time upper bound: cooperative
callbacks and host descheduling remain unbounded by this policy.

## Scored attribution

Diagnostic builds use a separately hashed fixture response and entry archive
with synchronous phase markers. The original fixture and frontend remain the
inputs to official scoring. For each timer, sample genuine time immediately
before callback invocation, then record it after callback return. Sum the
intersection of its deadline-to-start interval with the 480 scored intervals;
the complement is unscored. Canceled timers contribute nothing. Multiple timers
can accrue lateness simultaneously, so this sum can exceed elapsed run time.
The diagnostic reporting window includes initialization and pre-start waiting;
those portions belong to unscored time. Marker overhead and the tiny mark/call
gaps remain diagnostic overhead, not an official-score adjustment.

## Acceptance gates

Retain all baseline/candidate latency tables and source/configuration identities,
a measured spin decision, separate scored/unscored timer lateness totals, and
one final official Speedometer run at each of 1 and 4 vCPUs. Diagnostic boundary
instrumentation, if authorized, must be distinguished from official scoring.
No default artifact promotion unless both configurations improve. Existing
comparison data is in tests/runtime-performance/smp/comparison.md; current work
and incomplete gates belong in tests/runtime-performance/deadlines/.


## Recorded outcome — 2026-10-30

All three 600,000-callback probes passed; the final probe also passed 1,000 AP
timer checks. The before/after scored timer-lateness sums are 2062.226436384 and
2005.320383984 seconds; unscored sums are 23.583924704 and 14.918034928 seconds.
Each diagnostic closed 480 phases. These overlapping sums are not elapsed time.

Final official Speedometer: 1 vCPU 31.48 → 32.23 (+2.38%); 4 vCPUs
30.99 → 32.32 (+4.29%). Both completed all 480 steps with original fixture and
frontend archives. No promotion was performed. Single-run/historical-control
and profiling-asymmetry limits remain explicit in the
[complete evidence](../tests/runtime-performance/deadlines/README.md).
