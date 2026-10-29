# Goal 2 — deadline and wake latency

All five measurement stages completed; no default artifact promotion. Raw completed microbenchmark
serial logs, commands, image identities and checked JSON are retained in each
stage directory. `collect.py` rejects missing classes, incomplete samples,
inconsistent quantiles and failed guests. Units in JSON are nanoseconds.

The real ARM/KVM probe executes 100,000 callbacks per requested deadline and
100,000 remote enqueue-to-owner callbacks. Arm-to-dispatch includes the requested
wait; lateness subtracts that wait. Remote values include enqueue and notification.
All callbacks check their owner and CPU; any early timer callback is fatal.
Quantiles use nearest ranks 50,000 and 99,000. Sorting is outside measured classes.

Measurements use Spark3, four vCPUs on host cores 5/6/7/8, helpers on 9, and
512 MiB. Browser runs use the existing 8 GiB comparison profile. Host KVM
`halt_poll_ns=500000`, grow=2, grow_start=10000 and shrink=2 remain unchanged.
The existing Linux comparison VM was already paused and remains untouched.
Empirical maxima are not hard bounds on cooperative callback or host scheduling.

## Outcome

1.8 million measured callbacks across baseline, tickless WFI and spin runs
completed with no early timer dispatch. A further 1,000 AP timer checks passed.
The measured 5 ms threshold sharply reduces long-deadline p99 lateness; it spends
CPU time to do so. Scored diagnostic timer lateness fell 2.76%. Both final official
scores are numerically higher than their retained controls. These results do not
prove a hard host/cooperative-scheduler latency bound or statistical causation.

## Retained stages

- `baseline/`: additive absolute nanosecond benchmark timer API; original browser
  millisecond rounding and original idle policy. All 600,000 samples passed.
- `tickless/`: genuine nanosecond backend, exact earliest deadline, no invented
  idle tick, and WFI return accounting. All 600,000 samples passed.
- `tickless-red/`: rejected run. Measurements completed, but teardown exposed a
  bootstrap timer self-test that had accidentally relied on periodic idle.
  The fix waits for the finite timer/SGI admission test before handing timers to
  dispatchers. The successful rerun is separate; no failed run is accepted.
- `spin/`: 5 ms measured threshold; all 600,000 samples and a further 1,000
  AP timer checks passed. [Full latency tables and cost](latency.md).
- `diagnostic-before/` and `diagnostic-after/`: valid marked 480-step runs;
  [scored/unscored totals and limits](attribution.md).
- `official1/` and `official4/`: unmarked official runs at 32.23 and 32.32
  runs/min; [baseline comparisons and limitations](scores.md).

The remote producer requires a fresh owner idle entry for each send. This closes
reuse of the previous wait, but does not establish that the host has descheduled
its vCPU. Guest WFI/timer/SGI accounting cannot identify individual host KVM exits.
Timer and SGI observations may overlap. Remote wake still uses the existing
publication/epoch/SGI protocol.

## Diagnostic attribution

The user authorized separate marked diagnostic runs. `server.py --deadline-trace`
authenticates the official fixture first, then saves and serves a separately
hashed runner with two synchronous boundary calls. Official fixture files remain
unchanged. Each interval surrounds the step start mark through the async end mark;
marker overhead is included. Diagnostic scores are never promotion evidence.

The ordinary native frontend has no JavaScript console client. `prepare_entry.py`
therefore builds a diagnostic-only entry archive that installs a synchronous scalar
phase callback in the document realm. `package_entry.py` copies the parent bundle,
replaces only that archive and records the source, command and hashes. It preserves
unaccepted/incomplete audit status and explicitly excludes official scoring. Final
official runs use the original `osrasterinterface01` archives.

The executor timestamps callback entry before invocation and reports it after the
callback returns; canceled captures are excluded. The accumulator splits each
[deadline, callback-start] interval across the recorded scored intervals, including
callbacks whose lateness spans a boundary. Scored plus unscored equals total.
480 closed, non-overlapping phases are required; overflow/nesting invalidates the
report. The reporting window begins at native executor initialization and ends
at completed-result observation: unscored time includes setup and waiting before
the physical start, as well as inter-step intervals. Scored totals cover the 480
marked steps. `trace_tests.rs` verifies the split and rejection of a 481st phase.

`trace-only.patch` and its input hashes reproduce instrumentation on the frozen
baseline without importing deadline/idle policy changes. The before-run ARM idle
source hash is checked equal to the baseline; its millisecond arm calculation
and legacy backend remain unchanged. Instrumentation defaults off in official
runs. Diagnostic entry details are in `diagnostic-entry/`.

Policy and acceptance limits: [ADR 0120](../../../adr/0120-tickless-executor-deadlines.md).

## Reproduction

On the supported Spark3 runner, in an isolated source copy, select the recorded
Limine archive and run:

```sh
CARGO_BUILD_JOBS=4 ALUMINOS_TOPOLOGY_CPUS=4 ALUMINOS_QEMU_PINNING=5,6,7,8:9 \
  cargo +nightly-2026-10-26 xtask run --target aarch64 --case smp-deadlines --timeout 1200
```

For official browser runs, use the pinned `osrasterinterface01` candidate, cases
`browser-speedometer-smp-single` and `browser-speedometer-smp`, with pinning
`5:9` and `5,6,7,8:9`. Keep `ALUMINOS_DEADLINE_TRACE` unset. Start the visible
button through the existing physical input harness after inspecting cold load.
Each invocation freezes its source, archives, image, launch command and affinity.

Only diagnostic runs set `ALUMINOS_DEADLINE_TRACE=1` and select the separately
packaged `deadlinephase02` archive. Its exact descriptor and source identities
are retained in the diagnostic `inputs-after.json` files. Never use its scores
as official promotion evidence. `collect_browser.py` preserves the native score
and checks completion/trace conservation; it does not calculate a replacement.
