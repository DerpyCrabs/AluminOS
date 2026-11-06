# Current Ladybird port

`source.lock` pins upstream `51ef0d743ceca25863847f8cea208c1c6f7031ce`, selected
at the start of the November 2026 upgrade. Dependencies include ICU 78.3 and
Skia 148. This port replaces the January browser; do not add an old-engine
fallback. Generic native libc/toolchain inputs are reused, not the old browser.

The current engine boots the GPU desktop on Mind. The January shell implementation
and additive override build are removed. Pages, shell regions, decorations and
popups publish GPU images into the scene. Application profile descriptors now
select frontend-owned sessions; full application interaction remains unqualified.
The OS editor/IME protocol remains unfinished and explicitly unsupported.
Sustained 720p120 remains unverified. Native H.264 video now plays through the
current MediaServer, NVK decoder and same-device Skia sampling; the qualified
case includes a four-second 720p60 H.264 High/B-frame silent clip, not general
media compatibility or audio.
`mind/run.XrKNhZhv` passed two complete cycles with that stream, including replay,
pause, seek, resumed playback, final pixel comparison and GPU shutdown. The
decoders produced 522 and 523 native frames without CPU uploads. The fixture has
240 frames per pass; its SHA-pinned MP4 and independent final-frame RGB oracle
are in `xtask/fixtures/native-video-720p60.*`. Regenerate on Mind with
`python3 tests/desktop-media/prepare_gpu_video.py target/<new-directory> --encoder
/usr/bin/ffmpeg`; raw source and independent decode remain in ignored output.
Page publication counts are not proof of distinct physical scanouts or 120 FPS.

The idle GPU VM now reuses each 2 MiB leaf-table path within one bind/unbind or
release check, while rereading and validating every PTE. Thirteen GPU VM tests
pass, including region boundaries, stale old mappings and cache lifetime.
`mind/run.0GLOTzvh` passed two animation/input/shutdown cycles after this change.
The two 720p120 samples produced 1181/1178 GPU-ready page images and 1176/1104
observed output retirements. This variability still prevents sustained-120-FPS
acceptance. Raw timing and input evidence are in that report; the comparison of
native critical sections is retained at
`mind:target/ladybird-upgrade/leaf-batch-critical.json` (only intervals >=2 ms are
logged; these are observed samples, not a controlled standalone benchmark).
`mind/run.9x9WAfh7` extends this qualification with ordinary Play/Pause/Seek-start
buttons, replay and resumed playback in two complete host-validated cycles.
Each decoder closed with 76 native frames, zero CPU uploads, correct final
scanout quadrants and GPU shutdown. The >=64-frame requirement was also replayed
against both saved serial logs (`mind:target/ladybird-upgrade/video-controls-full-validation.json`).
Media validation reads the retained trace, not only the latest finite ring;
`run.zxchcZS9` preserves the earlier validator failure caused by ring eviction.

The two-cycle startup/input/window-drag and ordered shutdown check passed in
`target/remote-evidence/mind/run.biOqXe9j`. The final GPU readback was inspected:
Google and the desktop chrome render without visible corruption. The image is
retained at `target/ladybird-upgrade/gpu-current-google-final.png`; physical
monitor verification and performance acceptance remain separate.

## Ownership and contracts

- The OS owner hosts WebContent and synchronous DOM/OS bindings. The frontend,
  HTTP proxy and compositor have separate owners. Synchronous WebContent calls
  must not target its own owner; factory validation rejects that with `EDEADLK`.
- Desktop application bindings compile against the current JS API. Native
  async operations retain full document identities and validate the embedding's
  active-document mapping, never equality between a page ID and an OS view ID.
- Trusted HTTPS bindings require an explicit one-use grant for the exact URL.
  Frontend and WebContent both validate it; redirects do not inherit authority.
  Ordinary pages receive no bindings. The entry supports these grants and
  stable application profile identities. Hidden runtimes use upstream Hidden visibility, do not capture
  output frames, and reject display configuration and physical input.
- Embedded application surfaces use upstream navigation/history with an owned
  HTML resource. The native population extension preserves its granted HTTPS URL
  and origin; standard srcdoc retains its inherited origin. Surface bootstrap
  waits for `aluminos-native-ready` before calling its native attach method.
- Native application storage is frontend-owned. A profile shares its cookie jar
  and localStorage across windows; sessionStorage remains per traversable.
  WebContent mirror keys and storage-event delivery include the profile namespace.
  Cookie notifications are filtered by their actual jar. Each profile owns a
  browsing session and a dedicated HTTP client for cookies and HSTS; missing or
  disconnected profile clients fail closed. Application descriptors contain no
  borrowed jars; the frontend retains the session across window closure. This
  is in-process storage separation, not a process sandbox.
- Closing a window sends WebContent discard followed by a retirement barrier on
  its compositor connection. `NativeRetirement` reports success only after that
  ordered stream reaches the compositor and wakes its owner. It does not wait
  for already-transferred image leases. Missing pages and lost connections are
  errors, not successful retirement. The OS/app callers no longer schedule
  periodic GC to discover producer shutdown.
- `NativeComponent` stops and joins services before their borrowed resources
  disappear. The browser entry owns a joinable compositor thread; the shell
  adapter does not start a second detached one. GPU retirement follows service
  shutdown. Desktop startup waits for a usable frontend command target.
- `OwnerHttpBackend` hands requests to kernel HTTP on the OS owner. It bounds
  active operations and retained body bytes, applies backpressure and joins
  cancellation. Borrowed body chunks are copied once across this owner boundary.
- `NativeBrowserViews` maps monotonic OS identities to upstream views. One native
  Web VM serves multiple traversables; this is not process isolation. Private
  and ordinary sessions cannot silently share that client. HTTPS windows start
  their real navigation directly, without an intermediate srcdoc navigation.
- `NativeShellDocuments` keeps weak document references on the Web/OS owner.
  Trusted HTML bindings are installed after load and scoped to the active
  document. Navigation and close revoke OS-to-JS calls. Network windows receive
  no shell capabilities. Application profile and request-attribution routes are
  installed before navigation starts. Kernel HTTP observations use actual
  kernel request IDs and deliver completion once on cancellation or termination,
  retaining the completion callback even after its view closes.
- Input, metadata and resize use native view identities. Native frame captures
  seal view, viewport, configure/layout identity and revision before recording.
  Configure-ready notifications are retained under admission backpressure.
- Display-list IPC retains immutable native command storage and snapshots mutable
  frame properties. CPU diagnostic presentation reads pixels for verification;
  the GPU path publishes same-device images without CPU pixel readback.
- `NativeGpuFrameQueue` retains the latest frame per producer/view with bounded
  capacity. `NativeGpuRenderer` transfers accepted image leases to the OS scene.
  Buffer release stays on the GPU owner. Leases survive presentation shutdown;
  the native device remains alive until all GPU readers retire.
- A new configure identity must reach presentation even when pixels and extents
  are unchanged. PageClient requests the frame; compositor metadata invalidation
  bypasses unchanged-pixel suppression. Backing-store damage tracking repairs a
  stale buffer, while an already-current buffer skips painting.
- Font catalog, WebCompat data and licenses come from authenticated resource
  archives. Browser packages explicitly bind CPU or GPU presentation and their
  archive closure. The freezer and kernel reject mode/image mismatches.

Wasm JIT and WebGL are not enabled. Do not infer browser codec acceleration from
GPU compositing or from the presence of software codec libraries.

## Build and run

Desktop use is edit/sync/Git only. Run all builds and executable tests on Spark
or Mind. Use `scripts/remote.sh` for kernel builds and guest launches. Before
repeating a guest, inspect `target/remote-evidence/<runner>/latest.json`, its
report and final `outcome.json`; guest `TEST PASS` alone is insufficient.

On Spark 2, `/home/crab/Projects/AluminOS-build`:

```sh
python3 toolchains/cxx/current/prepare.py --work target/ladybird-upgrade/prepared-current
python3 toolchains/cxx/current/build-engine.py \
  --sources target/ladybird-upgrade/prepared-current \
  --sdk target/ladybird-upgrade/current-sdk \
  --work target/ladybird-upgrade/build-web \
  --rust-work target/ladybird-upgrade/rust-recipe \
  --graphics --web --page --gpu-page --browser \
  --skia-build target/ladybird-upgrade/build-skia \
  --target AluminOSCurrentServiceProbe --jobs 8
python3 toolchains/cxx/current/package-engine.py \
  --build target/ladybird-upgrade/build-web \
  --sdk target/ladybird-upgrade/current-sdk \
  --entry /home/crab/Projects/AluminOS-cxx-entry \
  --bridge /home/crab/Projects/AluminOS-libc-runtime-0058/evidence/allocator-bridge.o \
  --probe services --resources target/ladybird-upgrade/prepared-current \
  --output target/ladybird-upgrade/package-UNIQUE
```

Use the printed `absolute-manifest@sha256` as `ALUMINOS_CURRENT_ENGINE` with
`scripts/remote.sh run --runner spark-2 --target x86_64 --case cxx --timeout 45`.
The timeout is a bound, not a required delay. This exercises actual components
in an x86 guest on Spark; it does not deploy the browser to A2000.

For the actual CPU browser entry, build `AluminOSCurrentBrowserEntry` without
`--desktop`, package with `--probe browser`, and use `--case browser-google` on
Spark with the same manifest selector and timeout. Its pinned launch contract
has 8 GiB; the 512 MiB `browser` profile is unsuitable for this engine.

For GPU component qualification, build `AluminOSCurrentJSProbe` and package with
`--probe full`. Use its manifest with `ALUMINOS_MESA_BUILD=1 ALUMINOS_SKIA_BUILD=1`
and `scripts/remote.sh build --target x86_64 --case mesa-nvidia`. Transfer the
reported frozen FAT to Mind, then run `--case mesa-nvidia` with
`ALUMINOS_VFIO_ESP` and `ALUMINOS_SKIA_BUILD=1`. Never pass the build-time
`ALUMINOS_CURRENT_ENGINE` selector to a VFIO run.

For the full desktop, build `--desktop --target AluminOSCurrentBrowserEntry`,
package with `--probe browser`, then build `--case browser-nvidia` using the
manifest, `ALUMINOS_MESA_BUILD=1`, `ALUMINOS_SKIA_BUILD=1` and the built shell
assets in `ALUMINOS_SHELL_ASSETS`. Transfer that reported FAT to Mind and run
`--case browser-nvidia --timeout 45` with only `ALUMINOS_VFIO_ESP` selecting the
image. Set `ALUMINOS_VFIO_DRAG_SECONDS=6` for the short interaction check.
Verify the guest's engine revision; successful packaging is not deployment.

Package into a new directory after rebuilding the actual requested target;
configuration alone does not update its archive. Preserve failed attempts.
Do not sync sources during a live build. Transfer changed sources with fresh
mtimes (`rsync --no-times`) to avoid stale incremental objects. Resources,
compiler receipts and package hashes belong under ignored `target/`.

## Display scheduling qualification

Desktop damage is intersected with each output before scheduling composition.
Input/publication receipts name every affected output and its required frame;
acknowledgement waits for those frames, without blocking independent submissions.
Completed layout snapshots identify their actual output, and an older peer
snapshot cannot replace a newer observed desktop revision. No-visible-damage
transactions need no invented scanout.

`mind/run.WOzrFlO4` passed both animation/shutdown cycles with this scheduling:
1195/1039 presentations and 1180/1185 new page images over approximately ten
seconds. This remains variable and does not establish 120 distinct frames/s.
Saved-trace validation matched 1205/1204 input transactions with zero incomplete
transactions. Most moving-window input receipts targeted only output 1; shell
GPU publications still updated both displays almost every frame, which remains
an optimization target. The primary final readback retained a readable page
and intact chrome. Geometry, cross-output receipts and trace attribution have
executable regression coverage in desktop outputs, GPU presentations and UX tests.

The production entry forwards discovered display geometry and refresh rate to
the frontend owner. A window selects the output containing its largest visible
area; equal overlap retains its current output. Layout revisions are coalesced
and queue rejection retries the latest snapshot. Moving within one output does
not resend display metadata on every input event.

GPU progress prevents an unnecessary fallback sleep. Output retirement checks
all pending outputs once in round-robin order, so a slow output cannot hide a
ready one. No-ready-work polling remains bounded; the fallback interval is unchanged.

The GPU owner snapshots the retained device's display IRQ source before moving
it out of browser State. Geometry-only display metadata has no wake source;
consulting that placeholder lost display-completion notifications. The SMP
service now wakes the compositor using the retained source without borrowing
GPU state. Render batches now append host acquires for their participating
engine fences followed by FIFO NON_STALL_INTERRUPT. Ampere RAMFC routes that
interrupt to the runlist engine's firmware-selected vector. The owner clears
only that source before checking fences and FIFO drain; IRQ delivery alone
never releases resources. A bounded polling fallback remains.

`mind/run.fdIMpAyU` verified actual render IRQ delivery (vector 0), browser
animation and GPU shutdown in both cycles. It observed 1063/1137 presentations
in approximately ten seconds, below the preceding display-only IRQ result.
This establishes functional completion notification, not a performance gain;
compositor scheduling and missed refresh periods remain unresolved. Failed
GR-NOTIFY and generic-FIFO-vector attempts are retained in `mind/run.8QS6NHg3`
and `mind/run.CCDGye8P`.
`mind/run.MgRRY8ip` passed both animation and GPU shutdown cycles: 1189/1144
output presentations in approximately ten seconds, compared with 1176/1104 in
`mind/run.0GLOTzvh`. Hardware notifier deltas included 6/48 double-period gaps
(previously 20/93); longer gaps and run-to-run variability remain. These short
runs do not establish sustained 120 FPS. Regression coverage is in
`scripts/test-compositor-batch.py` and `scripts/test-nvidia-copy-irq.py`.

`mind/run.EJjUw9eh` verified two animation/shutdown cycles on HDMI 1280x720@120.
The engine selected 120000 millihertz. Median rAF intervals were about 8.33 ms,
GPU page-image readiness 8.48/8.52 ms and output retirement 8.39/8.37 ms.
Observed output throughput was approximately 115 compositions per second;
long gaps remained, so sustained 120 FPS is unproven. Publication acknowledgements
can batch across affected outputs and must not be used as second-output cadence.
The refined analysis of the retained traces is in ignored
`target/ladybird-upgrade/gpu-progress-revalidated.json`.

Reproduce with a frozen image built using `ALUMINOS_DISPLAY_MODES=800:cta47`
on the current test setup, then `ALUMINOS_VFIO_BROWSER_ANIMATION=1
ALUMINOS_VFIO_DRAG_SECONDS=10 ALUMINOS_VFIO_ESP=/absolute/fat
scripts/remote.sh run --target x86_64 --case browser-nvidia --timeout 120`.
The harness selects the highest-refresh discovered output, moves the actual
focused page there, and checks its engine rate separately from frame cadence.

Display-owned scanout translations now remain private to the render VM between
frames. Reacquisition renews the client identity without rebuilding page tables;
active scanout, pending flips and alias references still prevent early reuse.
`mind/run.fAgDZiK4` passed both native Mesa qualification cycles, including
cancel/reacquire, stale identities, alias retention, pixel checks and teardown.
Diagnostic startup readback must also wait for the other output's render fence:
one output's display retirement alone does not make the shared command buffer idle.
The mapping-change baseline is retained in `mind/run.Uq0Cwg23`, and the preceding
startup-readback failure remains archived in `mind/run.m3g7RwsW`.

GPU input admission no longer waits for every output to be idle simultaneously.
Submitted scenes retain immutable images; each output still gates reuse of its
own presentation slot. Coalesced input transactions retain individual completion
records naming their affected output frames. The earlier primary-only
qualification `mind/run.EWqVFyhw` passed
two animation/drag cycles and ordered GPU shutdown with no incomplete input
transactions. Routing p99 was below 1.71 ms in both cycles; this excludes device
arrival, DOM dispatch and panel latency. The selected-output intervals still
include missed 120 Hz periods, so this is not sustained-120-FPS acceptance.
The preceding missing input-frame correlation is retained in `mind/run.VcdIyZNr`;
the older global-idle input stall is retained in `mind/run.wHvXx6Zk`.

Owned GPU page tables use indexed physical extents and aligned 64-bit DMA
accessors rather than four separately fenced 16-bit accesses per entry.
Publication barriers, ownership checks and TLB invalidation are retained.
`mind/run.DSpkwrKr` passed both browser animation/input/shutdown cycles with this
path; sustained 120 FPS remains unproven. `scripts/test-dma-fields.py` checks
alignment, endianness, overflow, rejected writes and barrier counts on a runner.

## Browser video qualification

Build the current browser package with `ALUMINOS_MESA_STOP=1` in addition to the
GPU desktop inputs above. Run its frozen ESP with
`ALUMINOS_VFIO_BROWSER_VIDEO=1 ALUMINOS_VFIO_DRAG_SECONDS=1
ALUMINOS_VFIO_ESP=/absolute/fat scripts/remote.sh run --target x86_64
--case browser-nvidia --timeout 120`. The timeout is a ceiling; each cycle exits
when playback and the image's ordered shutdown qualification complete.

`mind/run.OzAWtcAV` passed both complete host-validated cycles: HTTPS MP4,
ordinary Play input, all 32 native NVK-decoded H.264 frames, media progress/end,
completed page presentations, final GPU pixels and decoder/compositor teardown.
The four-second 320x180 clip has no audio. Final pixels match an independent
FFmpeg BT.709 decode; raw captures and per-cycle validators remain in that run.
This is not a 120 FPS, physical-monitor, long-playback or audio acceptance.

User Timing observation is part of the current source patch set. Its scalar
hook accepts WebContent workers; page IDs are not assumed to equal the original
window ID after navigation. The obsolete January `user_timing.py` build overlay
has been removed.

## Evidence and outstanding work

Reports below are under `target/remote-evidence/<runner>/`; retained remote build
paths and raw logs are linked from each report. Earlier chronology remains in
Git and retained artifacts, rather than being a second implementation plan.

- `spark-2/run.3VHICIiy`: host outcome succeeds. Simultaneous same-origin windows
  preserve independent profile data and reject cross-profile storage/cookie events;
  same-profile windows share localStorage, sessionStorage stays per window, and
  ordinary windows remain independent. `run.zG3APvOO` also checks profile data
  after closing/reopening windows. Failed mirror/event regressions remain in
  `run.hdNGCKmz` and `run.b08WuOsn`. `spark-2/run.1APbfrvw` additionally validates
  profile HTTP cookies, Set-Cookie isolation, ordinary-page isolation, top-level
  HTTP navigation through response lease adoption, and unknown-profile denial.
  Reproduce with the current service probe and `scripts/remote.sh run --runner
  spark-2 --target x86_64 --case cxx --timeout 45`, selecting its authenticated
  package with `ALUMINOS_CURRENT_ENGINE`.
  `spark-2/run.WU68UjM9` also checks stable frontend profile lookup and kernel HTTP
  observation identity/lifetime across cancellation, duplicate late completion,
  start rejection, pause failure and cross-owner handoff. The production entry
  compiles with the new descriptor; this component run does not establish full
  application UI/feed acceptance on Mind.
- `spark-2/run.yvsQpOLa`: host outcome succeeds. The production surface bootstrap
  loads without an HTTP fetch, preserves its HTTPS URL/origin, and attaches only
  after document bindings are installed. Earlier `run.22HAwuti` retains the
  failed srcdoc-origin attempt. Custom application profiles remain unfinished.
- `spark-2/run.4Mbke3sO`: host outcome succeeds. A hidden HTTPS runtime executes
  JavaScript/timers, observes Hidden visibility, rejects output frame capture,
  and retires while another window remains alive. This is component validation;
  the complete application runtime still requires profile integration.
- `spark-2/run.ZZw7FwjE`: host outcome succeeds. A real HTTPS page invokes its
  granted native binding; another path and replay are rejected, including a
  forged request sent directly to WebContent. Desktop entry compilation passes;
  this does not verify the complete application profile or desktop runtime.
- `spark-2/run.TpnKdzeK`: host outcome succeeds. Current application bridge
  primitives preserve Unicode, settle native success/failure promises, and
  reject unbound or navigated documents. Desktop application units also compile;
  application profiles and the complete desktop runtime remain unfinished.
- `spark-2/run.Zq8EHNNy`: host outcome succeeds. A real page closes through the
  WebContent/compositor retirement barrier, after presentation-context removal;
  mismatched native identities and already-removed pages cannot report success.
  Other windows continue rendering. This is CPU component verification, not a
  complete A2000 desktop close/shutdown check.
- `spark-2/run.US3OfcQG`: host outcome succeeds. Actual frontend fixtures cover
  direct HTTPS window navigation, rejection before identity consumption, no
  shell bindings on network pages, independent windows, DOM keyboard/wheel
  input, same-size capture renewal with pixel checks, history and joined shutdown.
- `spark-2/run.x3o6lBNE`: successful same-size capture/input regression. Failed
  precursors `run.7USqEw2t`, `run.bUYRxVLb`, `run.sr71ZaTm` are retained.
- `spark-2/run.xT7NGv3U`: successful active-document invocation and revocation,
  including revocation inside a callback and denial after navigation.
- `mind/run.Y0XykSMW`: earlier A2000 component qualification, two successful
  cycles with renderer coalescing/backpressure, image leases, pixels and scanout.
  It predates the new metadata-presentation patch and is not hardware validation
  of the latest code or proof of current-engine desktop deployment.
- `spark-2/run.bdCbm7mI`: real Google homepage rendered through the kernel HTTP
  backend. Search-interaction validation did not pass; this is not a successful
  full browser gate. Image: `target/ladybird-upgrade/google-after-bitmap-fix.png`.

Finish the real shell/profile/retirement/IME integration and removal of obsolete
engine build paths. Measure and optimize the complete 720p120 pipeline, extend
video qualification beyond the short H.264 clip, and connect the current
AudioServer to native playback. Each requires its own runtime evidence;
component compilation cannot close these gaps.
