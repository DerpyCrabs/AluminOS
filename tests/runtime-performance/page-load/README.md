# Goal 1b page-load comparison

Historical qualification and withdrawn results are in [COMPARISON.md](COMPARISON.md).
Current investigations do not yet establish the goal's full performance acceptance.

Measure ten cold browser loads per page (official fixture-served Speedometer
index, Google consent) and configuration (native1, native4, Linux4). Do not start
Speedometer during this measurement. Its separate final native4 control remains
an official ten-iteration run.

The user selected the last changed displayed frame before a two-second visually
stable interval, rejecting failed and blank loads. Capture the real VM display
with a requested 10 ms interval after capture processing. Retain raw images and require visual review of each selected
frame. Stability is a finite observation, not a claim that no later animation,
network response or paint can occur. The interval used to establish stability
is excluded from load duration. Both browsers first load an empty HTTPS fixture with fresh process state. The
frozen native entry ABI only admits HTTPS, so both use the same empty fixture
instead of including native engine initialization in the measured interval.
Target-page resources/cookies are cold; fixture-origin setup is already done.
This includes TLS ticket warming when the service supports resumption; do not
describe these trials as cold TLS. Both configurations use physical QMP input
and timestamp Enter-send with host CLOCK_MONOTONIC. The endpoint is receipt of
the last changed displayed frame before the confirming stable interval. Native
now waits for QMP readability after Enter and timestamps before copying pixels
or scanning serial (`qmp-readable-v1`). Guest navigation/paint markers are
diagnostic only. Retain the sampled change interval and capture spans; no
capture acknowledgement is an engine final-paint event.

Native images use `test-page-load` to start on the empty fixture and timestamp
navigation and presentation. This does
not change frozen archives or move ImageCodec, which has no separate decoder
thread in this archive ABI. Each native and Linux trial boots a new guest. Each Linux trial
also launches a new browser with fresh cache/config directories; host/OS disk caches
are not flushed. Preserve8GiB,960×668,DPR1, host cores5–8 (native1:5), helpers9,
virt-8.2/GICv3/KVM/host CPU and the pinned QEMU and immutable browser inputs.
Run only one measured VM at a time. Native cycle profiles are diagnostic;
the comparison uses a fixed 99 Hz.
Aggregate native samples by actual vCPU thread
identity and retain network/TLS symbols separately from total CPU percentages.

Qualification found a real navigation failure before the comparison: the frozen
adapter can acknowledge an obsolete bitmap without replacing the displayed
reader. The OS backing-store retirement correction is documented in ADR0097;
its snapshot cost is included in all final native timings. Diagnostic trace
logging is removed from the final candidate. Preserve the failed pre-correction
matrix and diagnostic attempt separately; do not use their successful trials in
the final table. ImageCodec remains an archive-ABI limitation, not an affinity
policy result, and does not overlap decoding on a new worker.

`native.py` executes on spark-3 from a dedicated source copy. It runs the existing
xtask launcher, authenticates perf attachment through its affinity record, and
retains the original guest logs. Example:

```
python3 tests/runtime-performance/page-load/native.py --root "$PWD" \
  --output "$PWD/target/page-load" --page speedometer --cpus 4 --trials 10
```

A pilot does not grant acceptance to a full matrix. Measurements remain pending
until images, fixture/network results, profile attribution and all60 trials have
been checked. Report median and nearest-rank p90 (n=10: ninth sorted observation),
with every trial retained; never replace failures silently or mix source builds.

`summarize.py` requires ten reviewed successful loads in each cell and includes
every rejected attempt in its output. Additional attempts keep their original
numbers; they never overwrite a rejection. The recorded native4 Google set has
two rejected broken-logo captures and two additional accepted attempts.

The final control uses `control.py` and a reviewed index capture to identify the
real Start Test button before sending physical input. If the release server is
unavailable, `ALUMINOS_LIMINE_ARCHIVE` may name a retained Limine archive on the
runner. xtask verifies it against the existing dependency SHA-256 pin, copies
and verifies the build input, and verifies the extracted EFI image. This changes
neither the bootloader pin nor browser inputs. Failed pre-boot downloads do not
count as Speedometer executions.

The native comparison changes the available CPU count for all existing fixed
homes, including the already existing raster pthread. It is not an HTTP-only
ablation, so timing differences cannot be attributed solely to moving HTTP/TLS.
Google is a live public page with network and server variability; its selected
consent image is retained for each trial. Linux is collected as a separate block
on the same runner, with platform/frontend differences inherited from the SMP
comparison. No statistical significance or decoder parallelism is inferred.

Current TLS/deferred-activation candidate evidence is in
`/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/investigation/tls-matrix01/`. The Speedometer index series is complete:
native1 median/p90 305.46/354.13 ms, native4 78.75/126.88 ms, Linux4
53.84/95.40 ms (ten accepted trials each). Native4 has not met the Linux goal.
These are sampled upper endpoints; `summary.json` also retains lower endpoints.
Even the native4 aggregate lower endpoints (median 59.96, p90 107.90 ms)
exceed Linux4 upper endpoints in this series. This is not a confidence interval
or proof of reproducibility across independent series.

All thirty full final frames exactly matched their platform's manually inspected
reference, including browser chrome. `review_reference.py` labels this as
pixel-reference matching, not thirty independent human inspections. Native
source/profile verification, Linux boot/process/binary/viewport verification,
and host backing checks passed. Backing checks establish common VM/THP settings,
distinct QEMU identities and zero swap in the retained before/after snapshots;
they do not prove equal working sets or absence of transient swapping.

`resource_tail.py` analyzes existing server logs without launching guests. It
requires all eight target responses (index plus seven resources, including
`/resources/statistics.js` outside `/speedometer/`). All native trials resumed
six of eight target TLS connections; all Linux trials resumed eight. Native4
trial 10 completed the last server write at 46.50 ms, but its final-frame
interval was 122.81–141.41 ms: a remaining 76.32–94.92 ms. Server write completion
is not guest receive or HTTP callback completion. This interval includes
transport/delivery, engine, raster, composition, presentation and observation;
it cannot be assigned solely to rendering. The 99 Hz profiles are too sparse
to distinguish those causes per trial.

The dense activation pilot samples identify OS `CpuRenderer::render` and
`Active::present_display` as candidates for a focused measurement, not a proven
explanation of the long tail. Current code clears/composites the whole output
and publishes all visible pixels on each present. Linux's
[DRM damage helpers](https://www.kernel.org/doc/html/latest/gpu/drm-kms-helpers.html)
provide a reference for updating changed regions and synchronizing noncoherent
memory. Their availability does not establish which path this Linux browser
actually uses. Before implementing damage tracking, measure composition,
presentation and raster-delivery intervals separately, preserving owned
snapshots, volatile framebuffer writes, cache maintenance and final pixels.
Google, the final official Speedometer control and current-candidate lifecycle
stress remain required; this index series is not full Goal 1b acceptance.


Temporary owner/raster/timer traces, host tracing utilities, allocator probes,
and the unused RAM preallocation launcher have been removed. Historical
evidence and the pre-cleanup scripts are archived outside this repository at
`/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/`.
No new benchmark was run during cleanup.
