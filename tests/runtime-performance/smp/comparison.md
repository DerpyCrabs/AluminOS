# Final SMP comparison — 2026-10-29

| Configuration | Runs/min | Evidence |
| --- | ---: | --- |
| AluminOS,4vCPU |30.99 | stage6-final-native4/evidence.json |
| Linux,4vCPU, stock multiprocess Ladybird |30.20 | stage6-linux4/acceptance.json |
| AluminOS,1vCPU, same SMP runtime |31.48 | stage6-shared-native1/evidence.json |

All completed10iterations/16suites/480steps. Native4 is2.62% above Linux4 and
1.56% below native1. **No throughput improvement from four CPUs was measured;
no default artifact promotion.** Native1's31.48 is numerically level with the
historical accepted31.47; single runs do not prove statistical equivalence.
Both final native runs started after their first cold navigation without reload.

Final native4 has23,443 guest cycle samples. By sampled cycle periods: CPU0
93.96%, CPU1 3.07%, CPU2 2.22%, CPU3 0.75%. Engine70.63%, OS/Rust10.65%,
rpmalloc8.14%, other7.51%, libc1.51%, raster1.37%, unknown0.19%.
The largest flat symbol is JS::Bytecode::Interpreter::run_bytecode at10.69%;
rpmalloc5.54%, GetById4.08%, FutexWake1.79%, personality Backend::reap1.44%.
This demonstrates owner-heavy execution and limited overlap on other CPUs.
It does not prove which cost caused the1.56% difference, quantify presentation
lock contention or turn sampled cycles into wall-clock idle time.

The profile spans setup through shutdown, including unscored intervals. The
result was written before the perf-finish record; recorder SIGTERM alone is not
an early-truncation finding. Linux was not profiled; that instrumentation
asymmetry remains disclosed. Frozen-workload exceptions match the prior baseline
(30 Inferno `_unmounted`,100 already-started messages); completion is not an
error-free application claim. Ladybird algorithms and archives were not changed.

Final matching configuration and actual Linux service processes are recorded in
final-linux-comparison-provenance.json: identical QEMU SHA256, virt-8.2/GICv3,
KVM, CPU host,8GiB, vCPUs pinned5/6/7/8 and helpers9; native1 uses5 and9.
Same upstream revision197c851802f23cf956800d8dfe5083e18a424490, viewport960×668,
DPR1, authenticated official Speedometer2.0. Linux's retained platform build,
portable patches, Qt/Xorg/virtio-GPU and WebDriver flags differ from native
ramfb/fused frontend; these established caveats below remain. The existing
Linux4 run is reused because its binaries/configuration did not change.
All78 frozen native inputs were rehashed after each final native run, with
byte-identical manifests. The sole intervening source edit is excluded from both
SMP profiles (final-native-source-delta.json). Raw logs remain remote.

The six-stage disposition and explicit limits are in [ACCEPTANCE.md](ACCEPTANCE.md).

## Historical checkpoints (not the final candidate comparison)

### Initial SMP candidate measurements

The initial candidate completes official Speedometer 2.0 with Linux4 **30.20**,
AluminOS4 **30.68**, and AluminOS1 **30.98** runs/min. Each is one run with ten
iterations, sixteen suites and480 completed steps. All three final result screens
were inspected. Original JSON, captures and configuration are in stage6-linux4/,
stage6-native4/ and stage6-native1/. These are measurements of the retained source
snapshots before the subsequent console correction, not full SMP acceptance.

No default artifact promotion: native4 is below native1. Its1.59% difference from
Linux4 and−0.97% difference from native1 are arithmetic comparisons, not statistical
significance or causal claims. Historical accepted native1=31.47 was measured under
different conditions; the current30.98 is1.56% lower and does not prove the requested
absence of regression. Do not substitute the old score for this control.

All three use spark-3 ARM/KVM, the same QEMU binary SHA256
0b9c361c274b92b8ae3f4183900e7c9cc3a73150415be057bfad57abd1f7e446,
virt-8.2/GICv3, host CPU model and8GiB. Four vCPUs are pinned to physical host
cores5/6/7/8; one vCPU uses core5. Emulator/helper threads use core9. The owned
QEMU helper verifies actual thread IDs and affinity before cont. Linux is paused
while native measurements run. Actual content viewport is960x668,DPR1.

The immutable native candidate remains
osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c.
Linux retains the same upstream Ladybird197c851802f23cf956800d8dfe5083e18a424490
and existing stock multiprocess binaries, Release/O3/LTO-off and accepted portable
WebGL/font patches. Linux uses visible Qt/Xorg/virtio-GPU with CPU painting;
native uses its fused frontend/ramfb. Upstream WebDriver enables popups/autoplay
and disables site isolation/scrollbar painting; TLS validation remains enabled.
These differences remain explicit rather than being described as identical stacks.

Native4 and native1 additionally have99Hz cycles:G perf captures. Linux4 did not;
this instrumentation asymmetry is a limitation. The native4 capture attributes
96.869% of sampled guest cycle periods to CPU0,2.377% to CPU1,0.375% to CPU2 and
0.379% to CPU3. Unknown periods are0.0704%. It includes ready/inter-step intervals,
not only scored intervals. Sleeping WFI contributes no running guest cycles;
therefore compare neither its denominator nor idle fraction directly with the
old busy-polling profile. The profile demonstrates little work on the other CPUs,
not a proof of a specific causal bottleneck.

Independent audit blocks full acceptance on production panic isolation and
incomplete named service placement. Its console-contention finding was corrected
after these measurements and independently closed (stage4-console.json).
Network/TLS/request
poll and frozen ImageCodec remain owner-local. User authorized the sound longer
native Send-task direction without changing candidate archives; required ownership
boundaries and the decoder ABI limitation remain work. Intermediate white regions
appear in both native4 and native1 changing TodoMVC captures; final screens are
coherent, but this does not certify every intermediate frame.

Native1 and native4 profiles span437.22s and439.88s respectively. Summed sampled
cycle periods are1,617,138,627,476 and734,986,053,063. The native1 top flat symbol
is CounterReader::now_ns (49.08%); native4's is JS::Bytecode::Interpreter::run_bytecode
(11.96%). This is consistent with replacing busy polling by WFI, but flat samples
alone do not identify every call site and are not an energy measurement. Engine
cycle periods remain of similar order; no multi-core throughput gain was measured.
The Linux4 VM and fresh valid HTTPS fixture were resumed after native captures.

## Why four CPUs need not multiply the score

The authenticated official resources/benchmark-runner.js runs each test's
JavaScript synchronously, then measures the next timer callback and forces layout
with getBoundingClientRect (lines121–147). It advances to the next test only after
that callback; suites and iterations also run in sequence (lines194–273).
Additional CPUs therefore do not turn this workload into four independent
benchmark executions. Separate request/image/raster work can overlap only where
the browser and workload actually provide it. This source observation makes
near-equal scores plausible; it does not establish the Linux bottleneck without
a Linux profile. Historical Linux1=30.49 versus current Linux4=30.20 is not a
paired, profiled scaling experiment and cannot establish a multicore regression.

## HTTP service checkpoint (2026-10-29)

After native HTTP/TLS/request ownership moved to CPU2, the four-CPU candidate
completed all480 steps at31.27 runs/min. Its final screen and original JSON were
independently reviewed; see stage6-http-native4/evidence.json. The first attempt
expired at660s without a score; the successful retry changed only the observation
deadline to1200s. The perf recorder terminated before the final observation, so
its profile is incomplete diagnostic evidence, not a complete scored interval.

The same-source one-CPU build completed480 steps at30.67 after a physical URL
reload in the same guest. Its initial cold navigation remained white despite
resource completion and live owner/input processing. This defect remains open;
see stage6-http-native1/evidence.json and initial-white.png. No test was started
before reload. Its30s profile records pre-start waiting only. Do not describe this
as clean no-regression acceptance or silently replace the earlier30.98 control.

The previous Linux4 measurement remains30.20; no new Linux run is claimed here.
Decoder execution is still owner-local in these measured images. These checkpoint
numbers do not close the final SMP objective or authorize artifact promotion.
The Linux comparison VM was resumed after both native guests exited.

## Shared-runtime one-CPU result (2026-10-29)

The current native SMP service composition at1vCPU/8GiB completed the official
10iterations/16suites/480steps at **31.48 runs/min**. First cold navigation rendered
Start Test; one physical start, no reload. HostCPU5 and emulatorCPU9, identical
frozen78inputs rehashed after completion. See stage6-shared-native1/evidence.json,
cold-start.png and final.png. This replaces neither historical data nor the
still-pending final four-CPU comparison.

The flat cycle profile contains21,013 guest samples: engine74.09%, OS/Rust6.43%,
rpmalloc8.28%, other8.06%, libc1.50%, raster1.57%, unknown0.07% by sampled periods.
These are active sampled cycle shares, not wall-clock idle percentages or exact
benchmark-only boundaries. Recorder exit SIGTERM occurred after the result file
and QMP shutdown; that exit code alone does not prove an early cutoff.

The frozen browser logs the same Inferno `_unmounted` exceptions in prior stock
Linux and native runs (30 per completed run). Preserve that application behavior
and disclose it:480-step completion does not establish error-free application
execution. No browser/workload code changed. No default artifact promotion.


## Deadline-policy follow-up — 2026-10-30

Goal 2 measured exact tickless deadlines and a 5 ms short-wait spin threshold.
Final unmarked official runs are native1 **32.23** and native4 **32.32** runs/min,
versus retained controls 31.48 and 30.99. Both completed 480 steps after first cold
navigation; no artifact promotion. These are single-run historical comparisons;
the new runs omit the controls’ 99 Hz perf recorder. Diagnostic marked scores
are excluded. Linux VM and host KVM settings were unchanged. See the
[deadline report](../deadlines/README.md), [official results](../deadlines/scores.md)
and [ADR0120](../../../adr/0120-tickless-executor-deadlines.md) for latency tables,
scored attribution, spin cost and empirical-bound limitations. Earlier results
above remain historical evidence.
