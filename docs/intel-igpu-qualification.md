# Native Intel HDMI desktop qualification

Mind's Core Ultra 7 255H (PCI 8086:7d51) runs the shared Ladybird and Skia
desktop through Mesa ANV and the Intel HDMI output. The operator confirmed
the loaded browser page and scrolling on the physical 1920×1280 monitor.
H.264 playback uses Vulkan Video on the media engine.

On runtime revision 5c8acc3b, Mind Intel run 1794996743001585392-340510
verified video pixels, fullscreen and restore, decoder close, GPU shutdown
and the filesystem. The main session decoded 527 frames with zero CPU
uploads. Intel run 1794997142150227245-396415 passed scrolling and
shutdown in two consecutive VM boots. The final scanout from the second
boot shows the browser chrome and blue “BOTTOM” band. Mind NVIDIA run 1794996846317349371-355038 passed both profile
cycles, including write/read, displayed pixels and clean retirement.
Spark virtio run 1794996823041634706-3417553 passed HTTPS, JavaScript,
keyboard, pointer, three rendered states, shutdown and root verification.

On that revision the vkQuake comparison without GPU queries used demo1, 969
frames, 1920×1280, vsync off, one sample and identical Mind CPU pins.
AluminOS reached 301.0 FPS (1794997058703686341-384600), Linux 201.0 FPS
(1794997028766689768-380396). Median frame intervals were 3.173 and
3.398 ms respectively. The Linux total includes a 1427 ms final interval.
The comparison establishes the recorded results; the throughput difference
varies between runs.

## Supported scope

One physical GPU is selected per VM with `--gpu intel` or `--gpu nvidia`.
Intel selection removes the A2000 GPU/audio functions and their root port from
that VM; NVIDIA runs retain the existing VFIO/QEMU/ROM pins. No multi-GPU path
is introduced. CPU architecture, runner selection and GPU configuration remain
separate. Both configurations use the ordinary complete OS image and persistent
system root, with runtime application selection.

Only the observed PCI identity, topology, firmware and gfx125 command contract
are admitted. Future 358H support requires its actual hardware contracts and
qualification; this work does not imply compatibility. The original offscreen milestone used Vulkan 1.0. The HDMI browser path
requests Vulkan 1.1 for Skia. The tests below cover the named operations on
this device. The qualification covers HDMI and the H.264 workflow described below. Vulkan conformance and DisplayPort remain untested.

## Ownership and execution

- PCI/MMIO ownership, GGTT/PPGTT backing and firmware buffers are explicit native
  leases. The GuC firmware parser bounds CSS/upload/signature data; hardware
  authentication remains the GuC's responsibility. Firmware is pinned by the
  preparation script and verified before boot.
- The driver reads actual GMD, fuse topology, HWCONFIG and timestamp frequency,
  establishes forcewake/cache/PAT/interrupt state and registers the GuC CT and
  RCS context. It uses GuC submission, not a second execlists implementation.
- PPGTT replacement drains the queue and waits for full TLB invalidation before
  reusing backing. Null-initialized ANV heaps use a read-only zero page; owned
  allocations overlay it. Removal restores zero mappings before release.
- Submission completion requires the full sequence fence and expected RCS IRQ,
  not merely a CT acknowledgement. Timeout, stale receipt or partial transition
  permanently loses the owner and quarantines backing. Known pre-publication
  allocation/busy failures do not publish completion.
- The Mesa adapter borrows the existing native owner and one family-0 queue.
  It preserves Mesa compiler, ISL, BLORP, command emission and object lifecycles,
  without Linux DRM/GEM/context/scheduler abstractions. Single-device claims,
  live allocation and zero-reservation ownership constrain teardown.
- Shutdown uses ordinary Ctrl+Alt+Delete, joins input services, disables and
  deregisters RCS, retires the C runtime and verifies the root. Firmware/context
  backing remains retained through VM exit. By default the runner restores
  i915/GDM and verifies three Linux GPU fills after Intel assignment. An explicit
  development hold retains VFIO until the user requests release (see below).

The native ANV adaptation uses pinned Mesa
`b492b11ecf5a72aa74f818b45c4930cd334474d8`. Host Mesa CLC generates the real
internal shaders; target code includes the real Intel compiler, ISL, BLORP and
decoder libraries. No software rasterizer or fabricated GPU completion is used.

## Triangle verification

The ordinary `intel-offscreen` application creates an ANV instance and logical
device through public Vulkan dispatch, enumerates the admitted GPU and obtains
its graphics queue. It creates optimal-tiled RGBA images, render passes,
vertex/fragment pipelines and readback buffers, submits draws, waits for fences,
and compares every pixel against independent integer edge equations.

Two generations use different widths and colors: red at 64x64 and green at
96x64. Readback starts with poison bytes; checks include background and alpha.
Each generation destroys its Vulkan resources before the next one. The host
validator requires both exact successful frame markers before device destruction
and ordinary shutdown. Offscreen rendering and display presentation are reported
separately; presentation is not tested by this Intel application.

CPU regressions cover protocol framing, firmware bounds, topology, PPGTT/PAT,
IRQ/fence ordering, queue wrap, bounded waits, stale/partial replies, concurrency,
resource admission and terminal quarantine. The pixel oracle is tested against
golden scanline spans, poison/stale frames and corruption of every component of
every pixel. C adapter fixtures exercise production code with narrow API doubles;
the actual target build separately compiles against the pinned Mesa headers.

## Reproduction

```sh
scripts/remote.sh intel-qemu-build --machine mind
scripts/remote.sh intel-gpu-test --machine mind
scripts/remote.sh build --machine mind
scripts/remote.sh run --machine mind --gpu intel --case intel-offscreen --timeout 30
ALUMINOS_VFIO_BROWSER_PROFILE=1 \
  scripts/remote.sh run --machine mind --gpu nvidia --case browser --timeout 90
scripts/remote.sh build --machine spark-3
scripts/remote.sh run --machine spark-3 --case browser --timeout 45
```

Intel browser runs use the QEMU 11.1.3 build pinned by the Intel launch
contract. The stock build reported zero receive buffers for a single modern
virtio-net packet and the guest rejected it before the first HTTPS response.
The Intel QEMU build runs four RX-header tests against the candidate binary,
including split descriptors, merged packets and legacy headers. The Mind qtest
report is in `target/remote-evidence/mind/run.SwnVxDAm/`.

Intel assignment temporarily interrupts Mind's local graphical session. SSH
remains the control channel; no boot-time driver override or physical storage
passthrough is installed. A recovery timer protects against coordinator loss;
intentional coordinator death has not been qualified. The runner requires normal
VFIO/IOMMU isolation and interrupt remapping. Host i915's default identity domain
is not the guest's VFIO domain.

The earlier Linux-only fixture remains available through `intel-gpu-prepare` and
`intel-gpu-check`. It proves assignment/recovery, not native AluminOS rendering.
For a live session, `scripts/remote.sh intel-gpu-check --machine mind --host-only`
checks three 1 MiB Vulkan fills and readbacks on the active i915 device while
the graphical session keeps ownership.
See QEMU's [IGD assignment documentation](https://github.com/qemu/qemu/blob/master/docs/igd-assign.txt)
and Intel's [timestamp decoding reference](https://github.com/torvalds/linux/blob/master/drivers/gpu/drm/i915/gt/intel_gt_clock_utils.c).

## Evidence

Generated artifacts are retained under ignored `target/remote-evidence/` locally
and `target/xtask/logs/` on each runner. Read cycle `outcome.json`, raw serial and
`intel/host-restored.json`; a guest `TEST PASS` alone is insufficient. These paths
are evidence archives, not source fixtures.

| Check | Evidence | Result |
| --- | --- | --- |
| Initial Linux assignment/recovery | mind/run.yOI4L1e3 | Two guests and host GPU readback passed |
| Native device/queue lifecycle | mind/run.UHn2p33c | Two cycles, root and host recovery passed |
| Native triangle build | mind/run.enBwx64x | Ordinary system image built |
| Native triangles, final Vulkan 1.0 allocation | mind/run.G3vUZiyV | Two cycles, 4096+6144 checked pixels each, root and host recovery passed |
| NVIDIA final long profile workflow | mind/run.xUuubL06 | Two 30-second drag cycles, profile write/read, pixels, GPU retirement, normal shutdown and root passed |
| NVIDIA short profile workflow | mind/run.hTx9ZmSD | Two cycles, profile write/read and pixels, GPU retirement, normal shutdown and root passed |
| CPU regressions, final validators | spark-3/run.bPXQxFST | 27 Mesa, 498 architecture (one ignored), runner/fixture checks passed |
| aarch64 final system | spark-3/run.8TghlBUt | Browser/input/JS/HTTPS, root and ordinary shutdown passed |
| NVIDIA regression, initial limit | mind/run.t6ko2tB3 | Failed: drag unfinished within 45-second cycle; retained |
| NVIDIA regression, longer diagnostic bound | mind/run.UXSVvzu9 | Failed: input did not complete within 90 seconds |
| NVIDIA with prior NVMe topology | mind/run.N1DCtdnP | First cycle passed; second failed ordinary shutdown |

The first triangle run's cycle outcomes correctly report `triangle=true` and
`gpu_rendering_verified=true`. Its older aggregate flag also required physical
presentation, and its acceptance note still described the preceding stage.
The runner now separates those results and describes the actual pixel check;
raw older evidence is retained unchanged.

Earlier failed builds and experiments remain in `target/intel-*.log` and their
remote evidence directories. The detailed development chronology, including
intermediate limitations and failure references, is archived at
`target/intel-qualification-history-before-triangle.md`; it is historical, not
the current support contract. The GuC-disabled experiment `mind/run.TJItnM6h`
wedged its Linux guest and then recovered the host; it is not a supported mode.

Earlier NVIDIA browser input/shutdown failures remain unexplained. Input IRQs
reached the intended CPU, but expected input completion was missing; a longer
limit and adding NVMe did not consistently resolve the failures. Temporary probes
have been removed. The final clean image passed both full 30-second drag/profile
cycles, including normal GPU/filesystem shutdown. This satisfies the milestone's
regression workflow, but does not establish a fix or cause for earlier failures.
All 94 changed source/test/config files match between desktop, Mind and Spark
(`target/intel-final-source.json`, prose excluded).

Intel and NVIDIA final cycles use the same Mind kernel SHA-256
`0270c2df4cda5669cd450906df38e72d1ded1d89b0cd7230fa5210e98ea44182`.
Spark's kernel SHA-256 is
`53f02610c3c55caefd23ee10c0338bf88c5981251f161d5d83c0c63a81e856f1`;
its browser/input/JS/HTTPS, root and ordinary shutdown checks passed. The final
Intel host recovery restored i915/GDM and verified three GPU fills (3 MiB).

Additional diagnostic evidence: `mind/run.f5F6tmnD` passed two 30-second drag
cycles with temporary trace marks, but did not exercise normal shutdown. It is
not the final qualification image. Earlier short diagnostic runs intentionally
used a 35-second bound to locate progress and could not fit a full 30-second
drag after startup; their harness failure is retained, not a completion claim.

The baseline comparison at HEAD `83d6c5b7ced1b705b874993b59a99e5ac2adc200`
passed two long drag cycles (`target/intel-nvidia-baseline/target/remote-evidence/
mind/run.KZhQoKUX`), without normal shutdown. Its only checkout adjustment reset
Mesa CLC's cached build option; see `target/intel-nvidia-baseline-note.txt`.
The current implementation with a temporary state probe passed the long profile
write/read and shutdown workflow (`mind/run.Eb1nrchY`). These comparisons do not
establish a cause for earlier intermittent failures. The probe was removed.

The final renderer uses ordinary Vulkan 1.0 memory allocation; it does not chain
the unadvertised dedicated-allocation extension. Returning from the baseline
checkout exposed a stale Cargo build-script executable: the restored source had
an older mtime. Updating the build-script input timestamp forced its recompilation
without clearing caches; `mind/run.T5b4aw5X` built the corrected image. Failed
builds `mind/run.KN2ircNg` and `mind/run.aLko58fG` remain archived.

## Intel HDMI desktop on Mind

The connected monitor advertises 1920x1280 at 60 Hz. The guest reads its EDID
over GMBUS pin 2 and programs pipe A and DDI B. Pin selection is specific to
the verified Mind route. The host VBT capture and EDID comparison are under
`target/intel-display-discovery/`.

The observer saw vertical bars followed by a green ANV triangle on physical
HDMI in `mind/run.sTNGNJVS`. In `mind/run.1rRUcYYN`, two successive boots
passed frame comparisons, move and resize, GPU retirement and root validation.
The observer saw discrete movements. The ordinary browser uses the shared
Skia Vulkan backend. ANV copies the composed image on the GPU into one of two
linear buffers mapped in the GGTT. The compositor waits for the Vulkan copy
fence before programming the plane and for the live plane address before
reusing the previous buffer. Diagnostic captures read that same buffer.

Two consecutive browser boots passed scroll pixel and shutdown checks on Mind
in invocation `run-1794966822752805464-26792`. Visual inspection of the
second boot's startup and final scanout showed a white initial content area,
then the blue “BOTTOM” section with the scrollbar at the bottom. In the
ordinary browser run `run-1794973728986082677-1063558`, cycle 2's final
1920×1280 scanout (frame 965) showed “Ladybird on AluminOS”, the host HTTPS
document, IME and clipboard fields, and the desktop panel. These frames
establish the contents of the guest scanout buffer. Runner artifacts are under
`target/xtask/logs/<invocation>/` in the Mind build checkout.

To exercise the physical output across repeated boots, run:

```sh
scripts/remote.sh intel-gpu-hold --machine mind
scripts/remote.sh run --machine mind --gpu intel --case browser --timeout 150
scripts/remote.sh intel-gpu-release --machine mind
```

Hold records the original graphics session in the VFIO ownership receipt.
Release restores i915 and the session and checks host GPU readback. A failed
release retains the receipt for recovery.

## Vulkan Video

AluminOS uses GT0 for graphics and VCS0 on the media GT for H.264 decode.
Media control structures use CPU write-combining and GPU uncached mappings for
Xe-LPM+ Wa_22016122933. The frame allocator excludes these pages from the
write-back pool. The offscreen qualification compares all 24,576 bytes of a
decoded 128×128 NV12 image.

On Mind, Ladybird played the 720p60 H.264 fixture through fullscreen, replay,
seek and close. The main decoder session returned 526 frames with zero CPU
uploads. The final scanout pixel and GPU shutdown checks passed in
`run-1794967034109807689-57848`. The VM had no HDA function.

Intel browser presentations report the pipe A vblank timestamp sampled after
the new surface address latches. Earlier Intel reports used the alternating
buffer sequence as the timestamp; their cadence and drift values are invalid.
In `run-1794977045013349459-1578831`, 198 distinct decoded frames reached
scanout over 3.93 s. The median interval between changes was 16.67 ms and the
95th percentile was 33.33 ms. The decoder reported 524 frames in the main
session, zero CPU uploads, and verified close and shutdown.

Joining the scanout IDs to compositor capture-start events in that run gives
161 one-refresh intervals, 36 two-refresh intervals, and one three-refresh
interval. Median capture start relative to the preceding vblank was 2.29 ms
for one-refresh intervals and 12.31 ms for two-refresh intervals. Median time
from capture start to the new vblank was 14.38 ms and 21.03 ms respectively.
That interval includes waiting for the plane latch. These measurements do not
isolate GPU execution time.

## Intel vkQuake comparison

The Vulkan swapchain owns uncompressed Tile4 images mapped in GGTT. The
presenter waits for the image's rendering fence before requesting a flip.
The previous image becomes available after its successor latches. Teardown
restores the retained linear surface before releasing image mappings.

Run both guests on the same Mind iGPU with matching host CPU placement:

```sh
scripts/remote.sh quake-linux-build --machine mind
ALUMINOS_VKQUAKE_VSYNC=0 scripts/remote.sh run --machine mind --gpu intel --case vkquake --pinning 2,3,4,5:1 --timeout 120
ALUMINOS_VKQUAKE_VSYNC=0 scripts/remote.sh quake-linux --machine mind --gpu intel --pinning 2,3,4,5:1 --timeout 120
```

Both guests ran 969 frames of demo1 at 1920×1280 with immediate presentation
and one sample per pixel. AluminOS measured 163.8 FPS in
`run-1794963776158573278-3752492`; Linux measured 195.6 FPS in
`run-1794963476970711344-3705310`. The higher-than-Linux target remains open.
Before ANV advertised extended storage image formats, vkQuake disabled entity
SSAO on AluminOS. The earlier FPS measurements used different rendering paths.
With GPU timing enabled on both guests, that pinned demo measured 180.0 FPS
on AluminOS and 187.8 FPS on Linux. Median GPU elapsed times were 3.44 and
3.55 ms respectively. The median CPU duration of present was 3.21 ms on
AluminOS and 0.007 ms on Linux. The corresponding CPU fence waits were
0.005 and 2.84 ms. These waits occur at different points in the frame and
must not be added to GPU elapsed time. Per-frame traces are in
`run-1794967760986777302-169772` and `run-1794967796001657199-175329`.
Add `ALUMINOS_VKQUAKE_GPU_TIMING=1` to both comparison commands above.

After enabling ANV subgroup size control, FP16 arithmetic and extended storage
image formats, both games selected subgroup operations, FP16 and A2B10G10R10.
Mind invocation `run-1794969781618944974-477873` completed at 131.7 FPS with
a median GPU time of 5.55 ms. The Linux timing run above measured 3.55 ms.

Frequency sampling on the same Mind and pinned CPUs showed 800 MHz in all 15
native render-engine samples before the timedemo result (one later sample was
700 MHz). The probe read the low nine bits of MTL_MIRROR_TARGET_WP1 after every
64th engine kick starting at kick 128. Linux sampled gt0/rps_act_freq_mhz
every 100 ms over the application lifetime. Its 121 nonzero samples had a
median of 1600 MHz and a maximum of 2250 MHz. The sampling windows differ.
Invocations `run-1794970530196382167-589874` and
`run-1794970584176454744-598034` retain the native and Linux measurements.

With graphics GuC frequency control enabled, the fused limits read back as
800–2250 MHz. A sampled native run reached 2200 MHz. At revision `2c19c473`,
the uninstrumented presenter ran demo1 at 125.4 FPS with 5.65 ms median GPU
elapsed time. The matching Linux run reached 189.2 FPS with 3.45 ms median
GPU elapsed time (invocations `run-1794971944367031923-796708` and
`run-1794972078122743475-817057`). Median QueuePresentKHR time was 5.48 ms
on AluminOS and 0.008 ms on Linux. Sampling the two native presentation stages
every 64th call in `run-1794972971426859708-944126` located multi-millisecond
delays in the submit that consumes the render-finished semaphore. Submitting
the image to the presenter took under 0.014 ms in all 16 samples.

The Linux driver also advertises ray queries. vkQuake defaults to
`r_rtshadows 2`, and the native driver cannot use that path. The Intel timedemo
now sets `r_rtshadows 0` on both guests before demo1. With the arguments above
and GPU timing enabled, the native run `run-1794974747804517759-1220108`
measured 136.7 FPS (4.95 ms median GPU time); Linux
`run-1794974790821492397-1226462` measured 305.9 FPS (3.21 ms).
Both logs report vkQuake 1.37.1, four CPUs, immediate presentation, FP16,
subgroup operations, A2B10G10R10 color and D32_S8 depth.

Native ANV allows Mesa to allocate per-image CCS metadata for offscreen color
attachments. Scanout surfaces stay uncompressed. During demo1 four 1920×1280
images acquired AUX-TT mappings (`run-1794975810891674015-1387735`). Without
the probe, the native timedemo measured 151.0 FPS and 4.25 ms median GPU time
(`run-1794975349903688692-1316393`). In a Linux diagnostic pair, setting
`INTEL_DEBUG=noccs` for vkQuake gave 179.8 FPS and 3.81 ms, versus 312.0 FPS
and 3.08 ms with normal Mesa settings. Only the latter is the performance
target. Both Intel desktop comparison cycles and both browser scroll/shutdown
cycles passed with native color compression enabled.

Depth attachments may also use HiZ with CCS. ANV installed AUX-TT mappings
for two 1920×1280 HiZ images in demo1 (`run-1794976605331516230-1510696`).
The run without instrumentation measured 155.0 FPS and 4.04 ms median GPU
time (`run-1794976342233044897-1467989`). The interactive run
`run-1794976455082863051-1485483` captured the textured start map and HUD
after movement and relative mouse input, then shut down cleanly.

In the pinned immediate-mode run `run-1794978436541748851-1794373`, demo1
reached 167.8 FPS. Across 1087 successful game surface flips (including
startup), the mean time to enter the GPU owner was 1.47 ms. Address lookup,
display locking, register mapping/programming and waiting for SURFLIVE
together took 1.59 ms. Returning to the presenter took 0.17 ms. These
measurements begin after the rendering fence. They do not isolate hardware
latch latency. The run passed host validation and shutdown.

Two independent presentation experiments on this configuration passed host
validation. Reading the retirement counter without the output mutex reached
157.6 FPS (`run-1794978739290253164-1844179`). Placing the output worker
on the GPU owner's CPU reached 168.4 FPS (`run-1794978842180822380-1863008`).
Neither single run established a speedup over the observed native range.
Both experiments were reverted.

Interactive run `run-1794963362249495990-3687161` verified movement, relative
mouse input, a game screenshot, clean GPU shutdown and ext4 consistency.

At 1920×1280 with immediate presentation and GPU timing enabled, AluminOS
measured 188.1 FPS and Linux 319.8 FPS on the same pinned Mind configuration
(runs `1794981278463418875-2250458` and `1794981193710071745-2237057`).
An experimental change allocated private binary semaphore payloads when
enqueuing their signals. Median QueuePresentKHR time fell from 3.869 to
0.005 ms, while median frame-slot fence wait rose from 0.004 to 3.947 ms.
GPU elapsed time stayed near 3.9 ms and the run reached 180.5 FPS
(`1794982049582148874-2375703`). The change was reverted. Moving this
wait off the presentation call did not improve demo throughput.

Linux i915 trace (Mind run `1794983555908101538-2599781`, guest disk
`cycle-1/linux-root.raw:/var/log/quake-gpu.trace`) captured 18,524 events
without buffer loss. On RCS context 26, i915 queued sequence 762 at
15.001202 s while a kernel worker was waiting for sequence 760. That wait
returned at 15.003989 s. At the time of that comparison the native RCS owner admitted one outstanding
packet and rejected a second until retirement. Linux software retirement may lag
hardware completion; the trace establishes admission overlap, not parallel
GPU execution. Use the untraced pair above for the FPS comparison.

Counting unmatched queue events immediately before each new worker submission
in that trace gives five with no older request, 3644 with one and one with
two. The count is restricted to the four vkQuake task workers as submitters,
but includes all queue and retirement events on engine 0:0, context 26 when
tracking older requests. Across all submitters, every one of the 3693 queued
requests had a matching retirement. Linux thus normally kept a rolling pair
at software admission, while the native owner drains its pair as a group.
The sample does not support increasing the number of simultaneous requests
beyond two as a throughput goal.

For 3640 worker-submitted requests with both a wait-end and a retirement
record, the waiter was a Linux kernel worker. In 3637 cases wait-end preceded
software retirement (median lead across the 3640 pairs: 0.778 ms).
Retirement timestamps are therefore unsuitable as a proxy for the hardware
fence signal when estimating CPU wake latency.

With two-packet admission, Mind run `1794985080252927752-2830350`
completed demo1 at 170.2 FPS (969 frames, median frame interval 6.65 ms,
95th percentile 11.39 ms). Across the application lifetime, 529 of 535
paired submissions still had an outstanding first fence after the second
kick. This verifies queue overlap. This run recorded frame intervals only.
The queued ANV path publishes receipts without a wake event, so a host
thread waiting for a receipt can sleep until its next 1 ms poll. The
elapsed time attributable to that polling was not measured.

After allowing Mesa to observe the first GPU fence independently and keeping
the second slot open on a prefix-only poll, the pinned immediate-mode run
`run-1794985881695082531-2946812` completed at 261.8 FPS with GPU timing enabled.
Across 972 rendered submissions the median GPU elapsed time was 3.141 ms,
CPU frame-slot fence wait 0.005 ms, and CPU present call 0.120 ms.
The host validated timedemo completion, GPU shutdown and ext4 consistency.

The retained Linux trace from `1794981193710071745-2237057` and this
native run include the same CPU phase probes. Mean duration of the render
end task was 2.452 ms on AluminOS and 0.677 ms on Linux. Within the queue
measurements, mean present duration was 0.993 vs 0.008 ms and the 95th
percentile was 3.315 vs 0.014 ms. Mean GPU elapsed time was 3.261 vs
3.035 ms. Frame-slot waits were shorter on AluminOS (mean 1.032 vs
2.312 ms). These overlapping intervals cannot be added. Native Intel
presentation currently issues a semaphore-wait submission followed by a
separate empty submission carrying the output worker's render fence.

Combining the render-finished semaphore wait and presenter fence into one
submission in run `1794986418463530279-3024639` gave 265.2 FPS. Mean
present duration was 1.029 ms and the 95th percentile was 3.309 ms.
The experiment passed host validation. With essentially the same present
tail as the separate submissions, it did not justify a new WSI callback
and was reverted.

Present delays cluster on alternating rendered submissions. In the 261.8 FPS
run, 21 of 486 even ordinals and 328 of 486 odd ordinals spent over 1 ms in
present. Mean GPU elapsed was 3.247 and 3.276 ms respectively. Mean CPU
frame-slot fence wait was 0.014 and 2.051 ms. With the combined submission
the counts over 1 ms were 39 and 331. Linux had zero in either parity group.
The ANV owner drains both packets before admitting a third, even after
the first fence signals. This is a candidate for the alternating delay;
the trace records application submission ordinals, not RCS packet IDs.

In `run-1794987062076908536-3123908`, ANV appended the third RCS packet before
joining the second on 454 occasions during the application lifetime. It still
joined the second packet before returning from the third submit. The timedemo
reached 254.1 FPS and 38 even / 345 odd present calls exceeded 1 ms. Publishing
earlier did not remove the alternating stalls. The experiment was reverted.

Using seven non-interrupting prefixes and one terminal packet allowed the
third submit to return without joining the second. In run
`1794987338149907855-3165849`, mean present duration fell from 0.993 to
0.556 ms, but mean frame-slot fence wait rose from 1.032 to 1.625 ms.
Mean GPU elapsed was 3.314 ms and throughput was 255.1 FPS. Increasing
admission depth moved the wait and did not close the throughput gap. The
experiment passed host validation and was reverted.

In the Linux i915 trace, vkQuake's four task workers queued 3650 RCS
requests on context 26. Linux ANV builds the wait/signal syncobj arrays in
`i915/anv_batch_chain.c` and submits the execbuffer from the caller.
The native device adaptation forced Mesa's threaded-submit mode. Removing
that override retains the runtime's on-demand worker. Mind run `run-1794987811351135322-3234732`
passed at 254.2 FPS. Mean QueuePresentKHR fell from 0.993 to 0.010 ms,
while QueueSubmit rose from 0.015 to 1.116 ms. This localizes the remaining
host-side submission cost below the presentation entry point; it does not
establish a throughput improvement.

The 261.8 and 319.8 FPS runs used the same QEMU executable, q35/KVM,
host CPU flags, four vCPUs on Mind CPUs 2–5, I/O on CPU 1, 8192 MiB
preallocated RAM, and identical VFIO arguments for PCI 00:02.0. Host
scheduling reports verified the same nice and I/O priority. Linux booted
directly from its kernel and AluminOS through UEFI.

Matching each timed host iteration to its GPU submission by host frame ID
(excluding three startup submissions) locates most of the GPU elapsed-time
difference in frames 1–242: means were 3.935 ms native and 2.986 ms Linux.
Over frames 485–726 the means were 3.123 and 3.314 ms, and over frames
727–969 they were 2.939 and 3.112 ms. In that final interval native host
iterations still took 3.675 ms against 3.198 ms on Linux. GPU elapsed alone
therefore does not account for the late-demo throughput gap.

All 3651 i915 request-wait entries on render context 26 in the retained
Linux trace carry flags 0x2 (I915_WAIT_PRIORITY). In upstream i915,
i915_request_wait_timeout requests a frequency boost on this path if the
request has not started. intel_rps_boost excludes completed, already boosted
and low-latency requests. GuC SLPC applies a temporary minimum asynchronously
and restores the soft limit after the last waiter retires. The matching Mesa
tree defaults force_guc_low_latency to false. The trace has no request-start
or SLPC command observation proving that any particular wait raised frequency.
The native baseline set the SLPC maximum once at initialization.

Linux diagnostic run `1794988949116952715-3393134` read the GT0
debugfs guc_slpc_info counter before launch and after vkQuake exit.
Waitboosts increased from 1 to 5, with zero outstanding at both ends.
The four increases are GT-wide and cover startup, demo and interactive
validation. One-second snapshots are retained in the guest disk at
`/var/log/slpc-samples`. They do not identify individual frames or measure
the FPS contribution of waitboost. Earlier run `1794988830824705097-3376854`
only captured the initial counter before host scheduling validation failed.

Mind run `1794990547435957597-3616295` exercised a GPU-written request
start marker and a GuC minimum-frequency request on a blocking render wait.
The driver queued one boost across the application lifetime and restored the
800 MHz minimum before teardown (maximum 2250 MHz). The timed demo reached
261.4 FPS with GPU timing enabled and normal host validation passed. This is
within the previously observed native range. The run does not attribute an
FPS gain to frequency control. An earlier attempt stopped before vkQuake
because the diagnostic used the application console during early qualification.

For host frames 728–969, the waitboost run had 82 queue submits above 1 ms
and 62 frame-slot fence waits above 1 ms. The matched Linux run had zero
and 241 respectively. Native present averaged 0.009 ms. The host phase
covering input and console handling averaged 0.149 ms native and 0.004 ms
on Linux. These phase measurements do not timestamp the completion IRQ or
the waiting thread's subsequent wake. They cannot establish polling delay.

The rolling two-request owner polls the older receipt at capacity and
admits the next batch when that receipt has completed. In Mind run
`1794991396510728906-3738109` the last 242 frames had 16 queue submits
above 1 ms (mean 0.258 ms), and 210 frame-slot fence waits above 1 ms
(mean 1.938 ms). The corresponding counts before rolling admission were
82 and 62. GPU elapsed averaged 3.322 ms in this segment versus 2.850 ms
beforehand. Host validation passed at 255.6 FPS. This change reduced
observed submit delay without establishing an overall throughput gain.

A matched pair with raw begin/end Vulkan query ticks retained from the
existing per-submission query pools measured 261.9 FPS native
(`1794991630292254235-3772025`) and 288.4 FPS Linux
(`1794991586477332541-3765423`). For each of host frames 1–969, subtract
the previous submission's end tick from the current begin tick, modulo the
valid counter width, and multiply by the timestamp period. The mean interval
between measured passes was 0.576 ms native and 0.095 ms Linux. Mean time
inside the measured pass was 3.243 ms native and 3.373 ms Linux.
The interval includes any unmeasured GPU commands and scheduling delays.
Of the 969 native intervals, 100 exceeded 1 ms and accounted for 333 ms;
none exceeded 1 ms on Linux. Native QueueSubmit for those 100 submissions
had a median duration of 3.290 ms. These timestamps localize the difference
to the space between measured passes in this pair but do not identify the
blocking operation within QueueSubmit.

Blocking admission now passes the older receipt to the kernel. When the
older terminal interrupts with a newer prefix still queued, its acknowledgement
releases one admission slot. Resource teardown still requests the newest
receipt. Mind run `1794991894680458594-3812001` passed at 271.2 FPS.
Across the timed frames the mean interval between GPU passes was 0.573 ms
(112 above 1 ms), versus 0.576 ms before. The measured pass itself averaged
3.116 ms. This run does not establish a reduction in the inter-pass delay.

Diagnostic Mind run `1794992128785700591-3844851` bracketed native ring
submission with MMIO reads of RCS_TIMESTAMP (0x2358) and stored that same
register from the ring immediately before entering each user batch. The
instrumentation patch is retained alongside the runner logs as
`rcs-clock.patch`. Of 895 monotonically ordered batch-entry markers,
887 timed passes fell entirely between consecutive markers. Match the
Vulkan query ticks by their low 32 bits within this non-wrapping capture.
For all 70 matched inter-pass intervals above 1 ms, the CPU's first
timestamp was already later than the previous pass end. Median gap was
3.920 ms; median time to the CPU's first sample was 3.847 ms, the median
CPU submission bracket was 0.0034 ms and median batch entry to Vulkan
begin was 0.0047 ms. This localizes the long gaps in this capture upstream
of ring publication. It does not distinguish app scheduling, Mesa waits
or dispatch to the GPU owner. Diagnostic code was removed after capture.

Mind diagnostic `1794992380513865729-3882702` measured the C ANV owner by
receipt. In 86 of 114 inter-pass gaps above 1 ms the submit callback also
exceeded 1 ms; none of these 114 had owner mutex acquisition, admission
polling, blocking retirement, or allocation lookup above 1 ms.
In `1794992535078660120-3907009` the dispatcher's existing profile split
that callback into entry, execution and return. Join RCS-clock batches to
Vulkan query ticks as above, then select the RCS dispatch interval entirely
inside the matching owner's callback by its monotonic timestamp. Across
887 matches, 105 inter-pass gaps exceeded 1 ms. In all 75 of these with
QueueSubmit above 1 ms, dispatch entry to invocation exceeded 1 ms (median
3.278 ms); invocation and return medians were 0.006 and 0.007 ms. This
localizes this subset to admission/scheduling of work on the device home.
It does not identify the competing operation. Both runs passed validation;
temporary instrumentation is archived as `owner-span.patch` and
`dispatch-span.patch` in their respective remote invocation directories.

Mind diagnostic `1794992844825356181-3955004` captured all 7512 dispatcher
calls without overflow. Intersect each RCS interval from entry to invocation
with flip callback execution intervals on the same device home. All 60
matched cases with both an inter-pass gap and RCS dispatch delay above
1 ms overlapped a flip by more than 1 ms. Median delay was 3.265 ms,
median flip overlap 3.237 ms. The temporary instrumentation is archived in
the remote invocation as `dispatch-overlap.patch`.

Tile4 presentation now releases the device home between PLANE_SURFLIVE
observations. The output worker still retains the previous image until
the expected surface latches. Ordinary Mind run
`1794993014938050367-3981400` passed at 283.0 FPS. Mean inter-pass gap
fell from 0.573 to 0.417 ms and gaps over 1 ms fell from 112 to 56.
Mean measured pass duration was 3.118 ms versus 3.116 ms before.
The previous matched Linux measurement was 288.4 FPS at a 0.095 ms mean
inter-pass gap. A higher-than-Linux result remains unverified.

In the 283.0 FPS run, none of the 56 inter-pass gaps above 1 ms had a
QueueSubmit or QueuePresent call above 1 ms on that submission. Across
those same host frame IDs, native render-end task bodies had a 2.686 ms
median versus 0.679 ms in the Linux guest. Native diagnostic
`1794993257013332497-4016441` captured the existing display-wait region
around GL_AcquireNextSwapChainImage (present-wait throttling disabled at
vsync zero). Of 45 inter-pass gaps above 1 ms, 43 had this region above
1 ms; its median for the 45 was 2.663 ms. This measures the caller's acquire
region and does not distinguish unavailable images from delays in polling,
signaling or scheduling. The instrumentation patch is retained with the
remote invocation as `acquire.patch`.

Matched diagnostic runs measured the actual swapchain image count after
enumeration. X11 Linux requested three and received three
(`1794993475173780569-4048154`); native requested two and received three
(`1794993559680905390-4062645`). Across 969 timed host frames, median
image acquisition was 0.464 ms Linux and 1.563 ms native, with 26 and 573
acquisitions above 1 ms respectively. On native, pair the wait start and
return with the output worker's completion publication for the exact same
present receipt. Across the application lifetime, all 863 blocking waits
had ordered timestamps. In the 639 exceeding 1 ms, median time before
publication was 2.384 ms and median publication-to-return was 0.014 ms.
This measurement includes rendering, plane latch and worker scheduling
before publication. The instrumentation is in the native runner invocation
as `image-release.patch`.

The raw diagnostic scores were 278.0 FPS native and 207.1 FPS Linux. Linux
recorded one 1421.646 ms frame and a 1420.375 ms acquire during the demo.
This single pair does not establish a sustained native throughput advantage.

Two native captures split the interval from a blocking acquisition to the
successor flip publishing release of that exact receipt. Intersect the
successor's stages with the wait interval so work before the wait contributes
zero. In `1794993823767274790-4105522`, 682 of 684 release delays above
1 ms overlapped the HDMI flip call for more than 1 ms; only one overlapped
the render-fence wait for that long. In `1794993985051871447-4130821`,
682 of 688 such waits spent over 1 ms between returning from the first
surface observation and observing the requested PLANE_SURFLIVE. The median
overlap there was 2.215 ms with a median of 139 device-home observations
per successor flip. This interval includes scheduling between observations.
First dispatch, initial programming and return to the output thread each
contributed under 1 ms to all 688 waits. Patches are retained beside the
respective invocation logs as `output-clock.patch` and `flip-clock.patch`.

The Linux i915 async-flip handler enables the primary plane's flip-done
source (GEN9_PIPE_PLANE_FLIP_DONE, bit 3 for plane 1). Native diagnostic
`1794994265947055473-4172670` kept CPU delivery disabled, unmasked this
source in pipe A, cleared and verified its IIR bit before each arm, and
sampled it alongside SURFLIVE until the expected address appeared. All
1093 flips had a fresh identity bit by the final observation. Median time
to first event observation was 2.248 ms and to live-address observation
2.250 ms; none of the paired event observations preceded the live-address
observation by more than 0.100 ms. These polling samples do not measure
CPU interrupt-delivery latency.

On Linux, `1794994367498306440-4187922` counted X Present pixmap
CompleteNotify events consumed by the application's Mesa XCB connection:
3799 FLIP, two SKIP and zero COPY or SUBOPTIMAL_COPY across its lifetime.
The Linux guest actually used flips in this configuration. Its diagnostic
timedemo passed at 297.2 FPS. The two probes are archived beside their
respective invocation logs as `flip-event.patch` and `present-mode.patch`.

Linux run `1794994503304221752-15086` intercepted the XCB Present requests
issued by the game's Mesa connection as well as completed pixmap events.
All 3793 requests called xcb_present_pixmap with the ASYNC option, a nonzero
idle fence and no X wait fence. There were zero PresentPixmapSynced calls;
3791 FLIP completions were consumed before exit. The counts cover the
application lifetime. This rules out X11 explicit acquire/release timeline
points as an explanation for this guest's shorter image acquisitions.
An absent X wait fence does not establish that scanout can safely bypass
render retirement; implicit GPU buffer synchronization is a separate layer.
The probe patch is archived with the invocation as `present-requests.patch`.

The operator confirmed the Ladybird page and scrolling on the Mind's Intel
HDMI monitor during run `1794982834474253691-2495984`. Host validation
also passed the final scroll pixel check, browser GPU shutdown and ext4
verification. The final cross-architecture runs are recorded at the top of this document.

During the Linux timedemo on Mind at 1920x1280, 3710 consecutive
skl_plane_async_flip / flip_done_handler pairs had median latency 0.662 ms
and p95 0.937 ms (invocation 1794994678065095945-41025). The AluminOS
arm-to-first-observed-event median was 2.248 ms, which includes poll delay.
A separate Linux guest capture (1794994833240795167-63230, cycle-1,
linux-root.raw:/var/log/plane-regs) shows plane A DDB changing from
0x0fd20000 to 0x00120000 during gameplay. WM0 remains 0x80004010.
The Linux async plane control was 0x84000200 (linear); AluminOS also
supports Tile4, so the Linux block count alone is insufficient to select
a native allocation. See use_minimal_wm0_only in i915/display/skl_watermark.c.

With layout-specific WM0 and minimum async plane allocation, AluminOS
run 1794995055753724487-93983 completed the same 969 frames at 305.6 FPS
and passed shutdown and filesystem validation. Linux measured 315.1 FPS
with the register sampler and 295.1 FPS with function tracing. These
instrumented measurements do not establish an advantage over Linux.

Rebuilding the ordinary Linux root removed the register sampler. Linux run
1794995163746517934-110167 reached 307.3 FPS against the native 305.6 FPS
above, with the same CPU pinning, immediate mode and game GPU queries.
Joining the 969 timed host frames to submission timestamps gives mean
in-pass time 3.047 ms native and 3.158 ms Linux. The gap from the previous
pass end to the next begin was 0.214 ms native and 0.101 ms Linux at the
median (p95 0.248 and 0.120 ms). Only two native gaps and one Linux gap
exceeded 1 ms. The remaining difference in this pair is present even in
ordinary frames; the gap includes commands outside the query interval.

An isolated render prefix used to flush its batch caches once on return
and again when a waiter appended a terminal receipt. The latter packet has
no user batch. Keeping the ordered receipt and IRQ while dropping the
duplicate flush passed Mind run 1794995375070488959-139525 at 300.4 FPS.
Median inter-pass time remained 0.214 ms (969 timed frames), ruling out
that duplicate flush as the main source of the typical gap in this run.

In the earlier RCS clock capture, CPU publication had already finished
before the previous pass ended in 699 of 887 matched intervals. Their
median inter-pass gap was 219 µs. To split this on the current driver,
Mind run 1794995530898345935-162793 stored RCS_TIMESTAMP before each
batch, after returning from the batch/predicate helper, and after the
batch cache flush. Pair consecutive batches with the game's GPU queries
using the low 32 bits of the counter. Across 297 matched intervals
the median from the previous query end to batch return was 2.8 µs,
return to post-flush marker 154.9 µs, post-flush to next batch entry
54.2 µs, and entry to query begin 4.3 µs. These are GPU command-stream
intervals. The post-flush marker follows the CS stall and therefore
includes draining earlier outstanding work. The diagnostic patch is
archived as ring-phases.patch in the invocation directory. The ordinary
i915 gen12_emit_fini_breadcrumb_rcs path for this IP also programs a
dummy depth flush, HDC pipeline flush and the same cache/TLB flags.

Linux guest 1794995727509426144-191130 traced explicit GEM PAT requests
during vkQuake startup and playback using i915_gem_object_set_pat_index.
The main thread and its task workers requested index 1 for 56 allocations,
index 3 for 21, and index 0 for 8 (933/933 retained events including
default cache-level initialization and other processes). Default cache-level
events are not explicit PAT selections. The trace is in the guest disk at
/var/log/pat-requests; pat-requests.patch is beside the invocation logs.
Native binds every application PPGTT allocation with PAT 3, including
buffers that Mesa would treat differently. The native memory types currently
advertise host-cached, coherent access and return a CPU pointer to WB RAM.
Changing only the GPU PTE would leave CPU mapping/coherency semantics
unaccounted for. This capture does not measure Linux cache-drain latency.

Guest run 1794995938538122726-221985 paired explicit PAT selections
with object size and destruction (915/915 trace events retained). Track
vkQuake and its workers' selected objects by address, remove on
__i915_gem_free_object across all threads, and sum live bytes per PAT.
Peak live bytes were 216961024 for PAT 1, 59076608 for PAT 3, and
56971264 for PAT 0. The largest individual PAT 1 allocation was
67371008 bytes. The size field offset (216) was verified in the
matching guest kernel BTF. Raw data: cycle-1/linux-root.raw at
/var/log/bo-lifetime, with bo-lifetime.patch alongside the invocation.
The existing native WC pool reserves 16 pages for media control at boot;
serving ordinary ANV allocations requires a separate capacity policy.

Native ANV now requests CPU WC backing and GPU PAT 1 for BOs without
the host-cached allocation flag. Cached BOs retain WB backing and PAT 3.
The boot pool is capped at 256 MiB and one eighth of the selected usable
extent, subject to the existing media minimum; exhaustion permits a coherent
WB allocation. Public Vulkan memory types still advertise host caching.
Mind native timedemo 1794996509956416642-304653 passed at 324.7 FPS,
with median inter-pass gap 0.203 ms. The corresponding Linux run
1794996546772003323-310182 passed at 200.1 FPS, including one 1457.75 ms
inter-pass interval (median 0.080 ms); the previous ordinary Linux result
was 307.3 FPS. The outlier remains in the recorded result.

## Physical Mind desktop timedemo, 2026-11-19

Khadas Mind, Core Ultra 7 255H, Intel ANV, AluminOS booted from its SSD
partition. Each sample used a fresh boot. Spark launched vkQuake into an
800×600 desktop window on the 1920×1280 output with Ladybird still running.

```sh
python3 scripts/remote_control.py "$peer" launch vkquake --key "$key" -- \
  -window -width 800 -height 600 -nosound \
  +vid_vsync 0 +host_maxfps 0 +r_rtshadows 0 +timedemo demo1
```

| Boot | Frames | Time (s) | FPS |
| --- | ---: | ---: | ---: |
| 1 | 969 | 17.5 | 55.3 |
| 2 | 969 | 19.7 | 49.1 |
| 3 | 969 | 19.1 | 50.7 |

Median 50.7 FPS. The same command in QEMU with Intel passthrough produced
45.1 FPS in one run. All four desktop runs logged `Using FIFO present mode`
despite the requested `vid_vsync 0`. The SDL desktop surface advertises only
FIFO. The earlier 324.7 FPS measurement used direct immediate presentation
at 1920×1280. The physical boot journals are archived on spark-1 in
`~/.local/state/aluminos/benchmarks/mind-vkquake-20261119/`.

### Fullscreen application launched from the desktop

The authenticated remote command launches the installed game while the shell
is running. Use the current display mode for the fullscreen surface:

```sh
python3 scripts/remote_control.py "$peer" launch vkquake --key "$key" -- \
  -current -nosound +vid_vsync 0 +host_maxfps 0 +r_rtshadows 0 +timedemo demo1
```

| Configuration | Active display | Present mode | demo1 frames | FPS |
| --- | --- | --- | ---: | ---: |
| Mind, QEMU with RTX A2000 passthrough | 1920×1080 | IMMEDIATE | 969 | 620.7 |
| Mind, physical Intel HDMI | 1920×1280 | IMMEDIATE | 969 | 224.7 |

Both game processes exited with status 0. The NVIDIA run also bound F9 to
`quit` and delivered that key through the guest input path. Its host report
and serial log are on Mind under
`target/xtask/logs/run-1795077934442867974-45225/cycle-1/`.
The Intel journal is on spark-1 under
`~/.local/state/aluminos/benchmarks/vkquake/ff68240c57cc02e657093e4c90932622.log`.
These runs used different display modes and builds. The physical Intel
250 FPS target and repeatability remain open.

In a separate QEMU Intel desktop run with `-timedemo-gputimes`, the game
reported 305.9 FPS. Across 972 render submissions the median GPU interval was
2.990 ms and the CPU fence wait was 2.149 ms. The median queue-submit and
present call durations were 0.061 ms and 0.011 ms. These intervals overlap.
The profile output stopped during the post-demo render-join dump; the host
timed out waiting for shutdown. All four vCPU instruction pointers resolved
to the scheduler idle path in the final sample. The failed run and raw
timings remain on Mind under
`target/xtask/logs/run-1795078373896222814-110164/cycle-1/`.

The retained scheduler trace records render-related task 18 entering and
leaving execution up to guest time 156.424 s, including 5,832 transitions
between 120 and 130 s. The idle instruction pointers are a point sample.
The trace has no samples between 10 and 100 s and the task-running hook
filters by PAINT_TASK, so this capture cannot identify the game thread's
wait at the point where its console output stopped.

A follow-up observation on Mind established that stdout retained the end of
the report. While the render-join text was incomplete, the guest answered a
remote status request and accepted F9. The missing rows and terminator
appeared during normal exit. Flushing stdout after all timing sections lets
the original observer see the terminator before sending F9. Both follow-up
runs exited cleanly from an ordinary desktop launch.

| Intel QEMU profile on Mind | FPS | Mean GPU interval (ms) | Median gap between consecutive GPU intervals (ms) |
| --- | ---: | ---: | ---: |
| Before the flush change, run-1795078877441068389-184758 | 310.0 | 3.002 | 0.212 |
| After the flush change, run-1795078966835425847-200002 | 263.4 | 3.537 | 0.230 |

The intervals use the GPU timestamp pair for each of 972 submissions. The
gaps use the next start minus the previous end at the reported timestamp
period. The mean GPU interval increased in all four quarters of the demo.
Reporting happens after the measured frames. These samples give no basis for
attributing the difference to flushing. The 224.7 FPS physical run did not
record per-submission timestamps or GT frequency. Its bottleneck remains
unmeasured.

Intel QEMU run `run-1795079287971649046-248512` sampled the render clock
through the observation QMP socket during a profiled desktop launch. Look
up the Intel display function's memory BAR 0 using `query-pci`. Read
`BAR0+0x2358` (timestamp low word) followed by `BAR0+0xc60` (mirror
workpoint) with `xp /1wx`, sleeping 50 ms between pairs. The run retained
the host monotonic time and both raw words in `cycle-1/gt-workpoint.jsonl`
beside the serial GPU timestamps. Of the samples whose timestamp fell
inside GPU intervals 2 through 970, 54 reported 900–2000 MHz with a median
of 1700 MHz. Register reads were sequential, so the frequency is sampled
near the matched GPU interval. The game reported 324.1 FPS and exited
cleanly. The data establish active frequency scaling in this VM.

With 16 guest CPUs, the ordinary Intel desktop profile reached 253.0 FPS
with the default pool (run-1795079451462822188-274260), and 307.1 FPS
with `-pinnedworkers 0,1,2,3` (run-1795079606333909626-298603). The traces contain
16 and 4 distinct worker IDs respectively. The respective 95th-percentile
gaps between consecutive GPU intervals were 7.001 ms and 0.225 ms.
That build's native `Sys_PinCurrentThread` returned false
unconditionally (verified by disassembling Quake_sys_sdl_unix.c.o). The option
therefore changed the pool size while leaving CPU placement to AluminOS.
This was one profiled run per configuration.

On the SSD-booted physical Mind, the updated libc and four-worker command
completed 969 frames at 283.2 FPS on Intel HDMI (1920×1280, IMMEDIATE).
Spark launched the game and requested reboot after the result. The game
exited with status 0 and Linux SSH reported BootCurrent 0003. A second
boot accepted the same command and logged native game entry, then returned
to Linux without a timedemo result. Both journals are on spark-1 under
`~/.local/state/aluminos/benchmarks/vkquake/` (93e56a24f603184842cf2558fa89a22e
and e74de3cc3e6a6153a2642d11451da4e0). The second boot's reset cause is
unconfirmed. This verifies one physical result above target.

A further physical SSD boot reached 282.5 FPS with the same four-worker
command, IMMEDIATE presentation and 969 frames. The process exited with
status 0 and Linux boot entry 0003 returned (journal 4b23feb974b35c731fca725b76beec04).
Two further launches reset before a score (7682bd0a7135216c0fe3a8889e1dc92f
and ccd47f9f5f24893ab5d6b99c05a8313d). Both had authenticated watchdog
renewals. For the last launch Spark acknowledged renewal at 09:38:04 UTC;
the Linux kernel boot time was 09:38:20 UTC. The last observed game
initialization included swapchain buffers and `Creating pipelines`.
This bounds the observed progress, but the last archived line does not
identify the failing instruction. Linux pstore had no retained crash record.

### Physical desktop reset and timedemo exit

The retained boot console for `d655325a29d9fcc60b3917e9808c7199`
records a successful terminal interrupt for receipt 1617 with receipt 1618
still outstanding. ANV rejected the older completion, vkWaitForFences returned
VK_ERROR_DEVICE_LOST and the native component fatal path reset the machine.
The capture and symbolized postmortem are on spark-1 in
`~/.local/state/aluminos/benchmarks/vkquake/d655325a29d9fcc60b3917e9808c7199/`.
The native memory regression exercises that ordering, retires the older receipt
and checks that the newer one stays busy until its own completion.

For a desktop benchmark, launch vkquake with
`-current -timedemo-quit -nosound -pinnedworkers 0,1,2,3 +vid_vsync 0 +host_maxfps 0 +r_rtshadows 0 +timedemo demo1`.
The game queues its normal quit command after flushing the completed report.
Physical journal `9623231890eb1d9b5586df247f83d2a6.log` in the same archive
records two consecutive launches, 258.2 and 269.7 FPS and two successful exits.
The current port requests each worker's scheduler home at thread creation.
