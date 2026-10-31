# Input-to-flush harness

`compare_idle.py LEGACY1 DEADLINE LEGACY2 NEW_OUTPUT` implements the separate
prospective idle-policy rule: each kind's p50 **and** p99 must be at most
`max(two legacy controls)*1.10+1ms`, with all 400 trials accepted and zero rejected
in every run. It validates independent replay summaries and retains all three
distributions. The original 50ms DOM-marker gate is unchanged; this rule does not
measure first glyph or qualify that cap. Declare the rule before collection,
retain identical-source/pin/topology receipts and collect a fixed ordered L/D/L
without overlapping jobs. The comparator does not infer source equivalence.
Three Spark1 executable controls pass in
`AluminOS-perf-20261031-t3-e47bbcd0/target/input-idle-rule01.log`; run
`python3 -B tests/input-latency/test_compare_idle.py` remotely to reproduce.

Store run directories and analyzer output under ignored `target/` or
`artifacts/`, or outside the checkout. Do not copy raw trials, replay JSON,
traces or screenshots into the source tree. Keep reproducible harness code and
concise conclusions here. The existing Goal 3 raw archive is described in
[the artifact location record](../virtio-gpu/ARTIFACTS.md).

This measures a host software photon proxy, not physical illumination. Both
endpoints are QEMU log trace events: `qmp_enter_input_send_event` and
`virtio_gpu_cmd_res_flush`. QEMU 8.2.2's
[log backend](https://github.com/qemu/qemu/blob/v8.2.2/scripts/tracetool/backend/log.py)
uses host `gettimeofday` with microsecond resolution when `-msg timestamp=on`.
The [flush event](https://github.com/qemu/qemu/blob/v8.2.2/hw/display/virtio-gpu.c)
is inside command handling; it is not a compositor/vblank completion signal.
Clock or log-order regressions invalidate the capture.

`ALUMINOS_INPUT_LATENCY=1 cargo xtask run --target aarch64 --case browser-gpu`
selects the self-contained HTTPS fixture and enables these two trace events.
The Linux launcher has `--linux-desktop --input-latency-trace /absolute/new/path`
for the identical trace configuration. This does not select/pin matching CPU
resources or prove stock-browser equivalence; those remain separate gates.

The page changes a 24x24 sequence marker on actual textarea input or scroll.
The frozen native browser does not dispatch the DOM wheel event in the verified
probe, so scroll events, scrollTop, visible rows and physical input logs establish
wheel effects. Native discrete wheel policy is 120 CSS pixels per notch, matching the stock Linux4 Qt browser
observed in the pilot (five alternating notches end at scrollTop=120). Alternating down/up trials
avoid reaching a scroll boundary. There are no synthetic DOM input events.

`collect_native.py RUN_DIRECTORY --events 200` runs on the QEMU host against a
live diagnostic run. It separates physical press/release reports, releases measured keys after capture,
serializes QMP injection, waits for a marker-covering
flush, requests an on-demand screendump, and validates sequence/color. Captures
happen after the response; screendump delivery is not used as a latency endpoint.
The fixture/output geometry is currently fixed to the native 1024x768 profile.
Two unmeasured physical key events (insert/backspace) warm up the retained path;
the trace and warm-up capture preserve them separately. The native collector is
paired with `collect_linux.py`, which uses the VM QMP socket directly and accepts
its actual marker coordinates. Both use the same trace analyzer.

`trace_samples.py TRACE TRIALS_JSONL NEW_OUTPUT_JSON` independently verifies
capture hashes and correlates samples. Multiple unresolved marker-covering flushes, a flush during capture, overlapping
input, or the wrong sequence are rejected. An earlier full-screen flush may be
excluded only with a hashed capture proving the marker was still unchanged,
with no marker flush during that capture. Offline replay decodes every such
negative capture independently. This is needed when Linux flushes the full
output for an earlier character paint; the endpoint is the fixture's subsequent
DOM-response marker, not necessarily the earliest visible character pixel. A caret
flush outside the marker cannot become a response. Every attempted trial and
rejection remains in the raw evidence. Statistics use nearest rank, and complete
acceptance requires exactly 200 accepted key and 200 accepted wheel samples.
A smaller pilot never satisfies that gate.

Native guest logs additionally record receipt, SurfacePool paint completion and
flush-issued boot-clock stamps. The flush stamp is taken immediately before
request encoding; its log is emitted after all rectangle flush fences complete.
These stamps must not be subtracted from host trace timestamps. Serial tracing
has overhead and must be disclosed with the measurement configuration.

Run parser checks with `python3 -m unittest discover -s tests/input-latency -v`.
The matched-protocol native4/Linux4 200-event comparison, evidence paths and
limitations are recorded in [RESULTS.md](RESULTS.md). The intermediate native4
run predates oversized backing support and is excluded from that table.

`enable_linux_trace.py ROOT` preserves an already paused project Linux4 VM via
QEMU migration before restarting the same pinned executable/argv with trace
flags. It retains source state and transcripts, restores CPU affinity and leaves
the guest paused. It is explicit setup, never automatic collection behavior.

For a predeclared repeatability series, independently replay each run first,
then pass the ordered replay files to `compare_runs.py` using repeated
`--native FILE` and `--linux FILE` options plus `--output NEW_JSON`. It requires
200 accepted events per kind in every run, checks the saved summary against the
samples, and rejects duplicate run paths. It reports each run's p50/p99, their
range and median, and per-pair ratios. It does not pool away between-run variation
or claim statistical equivalence from a small number of runs. Retain failed
collections and report them; do not replace them with a better run.

Timing records use mandatory foreground serial output, unlike emergency
best-effort diagnostics. Capture occurs before console acquisition; flush logs
remain deferred until fences complete. A serial write failure fails acceptance.
Console serialization still adds measurement overhead and does not synchronize
host and guest clocks. Firmware and native drivers can reuse resource IDs, so
resource-number filtering alone must not identify the native trace boundary.

`guest_phases.py RUN NEW_OUTPUT_JSON` supplements an independently replayed
native run with guest-only receipt→paint→flush-issued intervals. It validates
warm-up/measured receipt counts and matches the complete ordered guest flush
signature list to the host trace suffix. A paint is accepted only if unique
after both the receipt and preceding flush. This is diagnostic ordering, not
an explicit browser-frame identity. It never subtracts host and guest timestamps;
phase percentiles must not be added to reconstruct a total percentile.
