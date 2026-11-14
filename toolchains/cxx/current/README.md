# Current Ladybird port

`source.lock` pins upstream `51ef0d743ceca25863847f8cea208c1c6f7031ce`, selected
at the start of the November 2026 upgrade. Dependencies include ICU 78.3 and
Skia 148. This port replaces the January browser; do not add an old-engine
fallback. Generic native libc/toolchain inputs are reused, not the old browser.

Normal browser builds require `ALUMINOS_CURRENT_ENGINE=manifest@sha256`.
The runner rejects retired ARM/x86 archive selectors before contacting a build
host; xtask has no January browser freezer branch, and kernel linking rejects
browser inputs without the current-engine marker. The frozen VFIO ESP remains
a separate runtime input. Profiles not ported to this engine fail explicitly.

The current engine boots the GPU desktop on Mind. The January shell implementation
and additive override build are removed. Pages, shell regions, decorations and
popups publish GPU images into the scene. Application profile descriptors now
select frontend-owned sessions; full application interaction remains unqualified.
The OS editor/IME protocol remains unfinished and explicitly unsupported.
Sustained 720p120 remains unverified. Native H.264 video now plays through the
current MediaServer, NVK decoder and same-device Skia sampling; the qualified
case includes a four-second 720p60 H.264 High/B-frame silent clip, not general
media compatibility or audio.
`mind/run.Xe8g18VB` passed two complete cycles with that stream, including replay,
pause, seek, resumed playback, final pixel comparison and GPU shutdown. The
decoders each produced 523 native frames without CPU uploads. The fixture has
240 frames per pass; its SHA-pinned MP4 and independent final-frame RGB oracle
are in `xtask/fixtures/native-video-720p60.*`. Regenerate on Mind with
`python3 tests/desktop-media/prepare_gpu_video.py target/<new-directory> --encoder
/usr/bin/ffmpeg`; raw source and independent decode remain in ignored output.
Page publication counts are not proof of distinct physical scanouts or 120 FPS.

Media validation reads the retained trace, not only the latest finite ring.
Earlier video fixtures and their failures remain in the archived reports; the
current fixture and acceptance scope are described above.

The two-cycle startup/input/window-drag and ordered shutdown check passed in
`target/remote-evidence/mind/run.biOqXe9j`. The final GPU readback was inspected:
Google and the desktop chrome render without visible corruption. The image is
retained at `target/ladybird-upgrade/gpu-current-google-final.png`; physical
monitor verification and performance acceptance remain separate.

The current AudioServer is hosted as an owned native component. Its tab registry,
audio-device registry and client connections are isolated by component owner;
shutdown disconnects clients and retires their mixers. AluminOS does not substitute
a NullPlaybackStream when the platform device fails. The two-lifetime service
fixture passed in `target/remote-evidence/spark-2/run.Hn9D14yV/summary.json`, including
missing-device rejection and pending-client shutdown. This report covers the CPU service test. The native HDMI/DP platform adapter
was subsequently verified on A2000, including physical playback confirmed by
the user. Private playback media were removed after that check.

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

Root raster regions follow an output-viewport revision, independently of native
window geometry. Metadata-only updates no longer resize/reconfigure the root
page. A successful DOM region commit renews its immutable capture, including
queue-backpressure retries; otherwise the initial panel could remain invisible.

The native Skia backend trims aged resources after five seconds without raster
or native scene submissions, on the same GPU owner. Its 256 MiB cache budget
still applies during rendering; teardown cancels maintenance before destroying
the context. `mind/run.JoZAobqU` measured synchronous age cleanup at 19.6/19.3 ms
inside active frames; the temporary instrumentation is archived, not shipped.

Native GPU publications use three backing stores: the scene can retain the
current image while the previous composition retires, without consuming the
next render target. CPU and unpublished surfaces keep their existing policy.
Leases still prevent early reuse; this adds one GPU surface per published
context, not an extra pixel copy or an unbounded frame queue. Run the production
buffer-state regression on Spark after preparation with
`python3 toolchains/cxx/current/test_buffer_pipeline.py <prepared-ladybird>`.

`mind/run.hvyxg7Av` passed both animation/input/shutdown cycles. Over ten seconds,
new page images numbered 1197/1199, compared with 612/1195 in the preceding
two-buffer run `mind/run.l2oDK0y5`. Output 1 retired 1200/1199 compositions;
hardware intervals were all 8.33 ms in the first cycle, with one doubled period
in the second. Neither interval repainted the root shell or composed unchanged
output 0. This establishes near-120 image production for this short workload,
not sustained distinct physical scanouts for arbitrary pages. The primary final
readback retains the launcher/task panel, readable page and decorations.
Raw counts and the inspected image are retained in
`target/ladybird-upgrade/buffer-pipeline-results.json` and `buffer-pipeline-final.png`.
The longer `mind/run.IpQhrJX8` observation joins imported image identities to
actual captured draw sources and completed output commands. Both 40-second
cycles passed all remote validators: 4754/4752 distinct page images appeared
in 4782/4783 completed compositions, with 28/31 repeated page frames and no
frames missing the page. Device-clock cadence was 118.85/118.80 image changes/s;
the largest unchanged-page intervals were 208/192 ms. Sustained 120 FPS is not
established. The trace places the long gaps before the next producer admission,
while native composition continues. Subsequent instrumentation in
`mind/run.sOOcbzHC` measured background GC mapping retirement taking 192–216 ms;
its first retirement overlapped the two longest page-production gaps.
The desktop wrapper failed after saving the successful report because its
script was edited during execution; the transcript and `wrapper-note.txt` in
that report preserve this separate failure. Do not rerun the guest merely to
replace that wrapper outcome. Negative source-identity/duplicate/missing-record
cases are covered by `tests/desktop-ux/test_page_scanouts.py`.

Native GC retirement now yields after 1 ms of completed mapping work, or the
upstream 64-block limit, whichever comes first. It never yields inside a mapping
retirement or while holding the allocator mutex, and other tasks' runtime does
not count against the next work budget. The prepared production loop is exercised
by `python3 toolchains/cxx/current/test_gc_budget.py <prepared-ladybird>`.
`mind/run.RIi7mgpG` passed the same 40-second animation and shutdown check with
4777 page images in 4799 completed compositions: 119.42 image changes/s, a maximum
device-clock image-change interval of 16.67 ms and no missing page sources.
This removes the long stalls in this observation, but occasional repeated frames
remain; it does not establish sustained 120 FPS. The inspected final primary
readback is `target/ladybird-upgrade/gc-budget-final.png`.
The same frozen `package-gc-budget` image passed both hardware-video cycles in
`mind/run.pnpfuQHo`, including final pixel validation and ordered GPU shutdown.

Geometry, cross-output receipts, root-region admission and configure retries
have executable regression coverage in desktop outputs and UX tests.
The intermediate `mind/run.FcWdmYFN` passed host validators but failed visual
inspection (missing root panel); it is not a qualified desktop image.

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

`mind/run.fdIMpAyU` verified actual render IRQ delivery (vector 0) and ordered
shutdown. This establishes functional notification, not a performance gain.
IRQ regression coverage is in `scripts/test-compositor-batch.py` and
`scripts/test-nvidia-copy-irq.py`. Earlier timing samples and failed IRQ attempts
remain in `target/remote-evidence/mind/` and Git history.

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
Each idle bind/unbind or release operation reuses its 2 MiB leaf-table path
while rereading every PTE; that cache never survives the operation. GPU VM tests
cover region boundaries, stale mappings and cache lifetime.
`scripts/test-dma-fields.py` checks alignment, endianness, overflow, rejected
writes and barrier counts on a runner.

## Browser video qualification

Use the ordinary GPU desktop inputs above. Run its frozen ESP with
`ALUMINOS_VFIO_BROWSER_VIDEO=1 ALUMINOS_VFIO_DRAG_SECONDS=1
ALUMINOS_VFIO_ESP=/absolute/fat scripts/remote.sh run --target x86_64
--case browser-nvidia --timeout 120`. The timeout is a ceiling; each cycle exits
when playback and ordinary system shutdown complete. The host sends
Ctrl+Alt+Delete after playback; there is no self-stopping kernel variant.

For a diagnostic iteration, `ALUMINOS_VFIO_CYCLES=1` runs one browser cycle
through the same validators and records that choice in `requested-command.json`.
Omit it for the default two-cycle reset qualification; a single cycle does not
prove repeat startup after GPU teardown.

The current fixture is the four-second 1280x720@60 H.264 High/B-frame silent
clip described above. It is displayed in a smaller browser element; decoded
resolution does not establish fullscreen 60 FPS. The host drives ordinary
Play/Pause/Seek-start controls and checks replay, progress, final pixels against
an independent FFmpeg decode, and decoder/compositor teardown. This is not
physical-monitor, long-playback or audio acceptance.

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
  failed srcdoc-origin attempt. Profile isolation is qualified separately above.
- `spark-2/run.4Mbke3sO`: host outcome succeeds. A hidden HTTPS runtime executes
  JavaScript/timers, observes Hidden visibility, rejects output frame capture,
  and retires while another window remains alive. This is component validation;
  complete application UI/feed interaction remains unqualified.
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

The native playback adapter uses a joined HDA worker, link-position timestamps,
period PCM conversion and explicit drain/discard. `spark-2/run.23tOGqjn` verifies
these controls against a simulated device in the real guest, including busy
rejection and two lifetimes; it is not audible-output or A/V-sync evidence.
Suspended streams release the physical lease and reacquire it on resume.
`mind/run.Rt5bT3tv` passes the short H.264/AAC browser gate: play, pause, seek,
replay, 532 native NVK outputs with zero video CPU uploads, nonzero HDA PCM and
link progress, final scanout pixels, and joined browser/Skia/GPU shutdown. The
saved screenshot is `target/ladybird-upgrade/final-audio-video.png`. This is one
short run with a 320×180 CSS video; audible output, measured A/V synchronization,
fullscreen 720p60 and multi-minute stability remain unqualified.
The active lease is currently exclusive: simultaneous tab outputs require a
shared mixer. The DMA period/ring geometry comes from the kernel; the requested
Ladybird latency is not yet negotiated.

Finish full application UI/feed and editor/IME integration. Measure and optimize
the complete 720p120 pipeline, extend
video qualification beyond the short H.264 clip, and verify audible output and A/V synchronization on the physical HDMI output. Each requires its own runtime evidence;
component compilation cannot close these gaps.
