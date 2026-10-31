# Matched native idle measurement

This helper measures one, two, then one real Derp library app windows in one
ARM/KVM VM. The primary browser and shell stay present throughout. It changes
no browser, driver, frontend, source pin or launch profile. It never grants
video or full-case acceptance.

Use the explicit combined profile and its own four-file backend from README.md.
Supply a completed build's closed launch directory, not a newly composed QEMU
command. On the allocated ARM runner:

```
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/test_idle_oracle.py
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/run_idle.py \
  target/xtask/logs/INVOCATION/aarch64-browser-desktop-media-RUN \
  artifacts/platform/idle-aba --seconds 20 --settle 8
PYTHONDONTWRITEBYTECODE=1 python3 tests/desktop-media/idle_oracle.py \
  artifacts/platform/idle-aba
```

The helper verifies pinned QEMU/slirp/firmware, the closed contract and exact FAT
manifest. Only the copied boot clock scalar changes; VARS starts from the pinned
pristine template. Certificates, fixture source, helper/oracle hashes, original
image hashes, command, QMP, raw serial, HTTP headers, all samples and captures
remain in the new ignored output directory. Existing output is rejected.

Outside each measured interval, physical Ctrl+click selects and deselects the
tone row. A pre-input RGB baseline is explicitly **unqualified**. Selection and
restoration each require a fresh body proof for the target view, its actual
Page viewport, at least64 samples, and a matching independent QMP raster.
Selection changes full content RGB; restoration must reproduce it exactly.
Opening an extra media view instead fails the live-window check. The second
app stays foreground after launch. Its close requires actual collection,
FIFO retirement and native removal before A2 verifies restored first-app input.

Coordinates are specific to the authenticated1024x768 fixture and long library
titles. In the frozen shell, task buttons follow **z order**, not stable app
identity: after opening4 the order is[1,3,4]; focusing3 changes it to[1,4,3].
The helper deliberately avoids that intermediate focus. Duplicate titles do
not identify a view. Per-target input/paint checks must remain even if selectors
change. Runs01/02 preserve the failed fixed-third-tab assumption; they are
helper-selector negatives, not evidence of a native routing defect.

Each phase settles8 seconds, then samples host `/proc` once per second for20
seconds. QMP identifies the sole vCPU thread before measurement. Process and
vCPU user+system CPU time are reported separately as a percentage of one host
CPU. Linux already includes guest time in user time, so guest time is retained
raw and **never added again**. PID/start-time identity, monotonic counters and
timestamps, stopped/exited threads and monitor intervention are checked. No
screendump, input, pause or other QMP command occurs during measured intervals.
Sample-read spans, raw stat/schedstat, affinity and host load are retained.

Existing guest logs expose service-poll counters every4096 and presentation
counters every64. Their differences are sparse marker deltas with explicit
quantization bounds, not exact phase counts. Exact logged composition/copy
records are counted independently. The ordinary profile exposes no exact HTML
render-task count. HTTP/SSE **response headers** and owned fixture TCP states/
queue occupancy are recorded; these do not measure SSE body throughput.

## Source inventory and interpretation

`personality/browser-shell/ShellView.cpp` owns one16ms Core timer per UI view;
the pinned `AluminOSBrowser/NativeView.cpp` owns another for the primary view.
Both call the global HTML rendering-opportunity queue. The exact pinned
`LibWeb/HTML/EventLoop/EventLoop.cpp` checks `has_rendering_tasks()` before
iterating navigables. Multiple timers therefore do not establish redundant
rendering work. `Navigable::has_a_rendering_opportunity()` currently returns
true, but a queued opportunity alone does not establish a paint/presentation.

Additional apps change DOM, heap/GC, SSE subscriptions and ordinary event work.
Phase order and host scheduling also matter. A/B/A2 helps expose drift but does
not isolate timers from those confounds. Saturated CPU percentages cannot rank
the cost of phases. No timer/runtime optimization or Linux-relative claim is
authorized by these measurements alone.

Host accounting references: [Linux proc documentation](https://docs.kernel.org/filesystems/proc.html),
[thread/group stat implementation](https://github.com/torvalds/linux/blob/v6.17/fs/proc/array.c),
and [guest-time accounting](https://github.com/torvalds/linux/blob/v6.17/kernel/sched/cputime.c).

## Spark1 frozen966 checkpoint

Own runner root: `/home/crab/Projects/AluminOS-platform-d72254c1`.
Boot directory:
`target/xtask/logs/run-1793418542989297791-792117/aarch64-browser-desktop-media-1793418592447505616-792117`.
All phases use the same966b9c7 source, normalv6 object, accepted77 inputs,
private QEMU/slirp, frontend and four-file backend. No phase rebuild occurs.
Actual matched output is `artifacts/platform/idle-aba03/`; failed01/02 and their
executed helpers remain beside it. The third-tab mistake was corrected by
keeping newly launched4 foreground, not by changing native focus or routing.

| Phase | Real app views | Process CPU | vCPU CPU | Logged compositions/copy bytes |
| --- | --- | --- | --- | --- |
| A1 | 3 | 99.940% | 99.990% | 0 / 0 |
| B | 3,4 | 99.938% | 99.938% | 0 / 0 |
| A2 | 3, after4 retirement | 99.993% | 99.993% | 0 / 0 |

Each interval is20.001–20.003s; maximum sample-read span4.05ms. There are no
measurement-time QMP commands. All three physical selection/restoration pairs,
latest native body and overlay versus QMP, actual Page dimensions, raw CPU/log
recalculation and ordered quit/exit0 pass independent replay. Sparse poll marker
deltas are12288/20480/16384, with broad bounds8193–16383/16385–24575/12289–20479.
These cannot establish an exact per-phase task or poll cost.

**Confounds:** established owned fixture TCP connections go2→2,3→1,0→0.
Two native HTTP timeouts occur during B; SSE header counts are cumulative and
do not establish active subscriptions or body-byte throughput. GC occurs in
A1/A2, and host one-minute load drifts1.83→2.78. No new HTTP response headers
occur inside the intervals. The A2 network state differs from A1, so even the
return phase is not a controlled timer-only comparison. The supported result
is idle vCPU saturation without logged presentation work, not a cost ranking,
redundant render-task finding, improvement or Linux comparison.

Eight ARM accounting controls pass. A mutant that adds advancing guest time
to user+system fails the CPU test. Independent actual-data mutations reject a
changed body pixel, unqualified second-app body, future capture serial tail and
measurement-time screendump. Mutation logs/copies remain in
`artifacts/platform/idle-controls03/`; replay command log is retained locally
as `artifacts/platform/idle-replay01.log`.

Review anchors (SHA256): result`e8697fd85f5e5199a5844f6d8734222e6fa1a3889ad3dcabc07df56851eb1dc6`,
serial`fa8c63fe10720307c1723bed4a73d2d15651a6a9bfa3849c3e2c9d3b7d464e1c`,
QMP`7ed5bdcac8a4c42f513a3f01fe8b494b07263f8485a3ec02abf323804562cacf`.
The executed helper is`8e1b2feffa23b267fb686041d5fa0100b886e1639d894b0eef2bb216400e11fe`;
its original accounting is frozen separately from the subsequently strengthened
independent replay verifier. No guest rerun is needed for that replay-only change.

The next investigation is read-only wait/wake/task-path diagnosis. A useful
counter proposal must distinguish native service polls, runnable owner jobs,
due timers, actual wait entry/return and wake reasons. Shared owner/runtime
instrumentation requires coordination with shell activation/input work first;
these results authorize no shared refresh-clock change.

Parent verification passes nine ARM controls and independently replays all raw
phases/captures. It also binds each parsed sample to its raw `/proc` record and
the vCPU identity returned by QMP. Before that check, changing parsed vCPU ticks
and recomputing summaries falsely reported roughly50% while preserving raw
records near100%; the strengthened verifier rejects that counterexample and
still accepts unchanged03. No guest rerun follows from this verifier-only fix.
Parent data: ignored target/parallel-arm-integration/idle-review/.
