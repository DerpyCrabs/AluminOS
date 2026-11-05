# Current Ladybird migration

`source.lock` pins upstream `51ef0d743ceca25863847f8cea208c1c6f7031ce`,
selected at the start of the November 2026 upgrade, with ICU 78.3 and Skia 148.
**The deployed browser still uses the January SDK.** This directory qualifies
its replacement; frontend/network integration, 720p120 measurements and hardware
video decoding are unfinished.

`package-engine.py --resources <prepared-current>` additionally builds the
native USTAR resource bundle from the authenticated current source archive,
including `WebCompat` rules at their resource URI, pinned Liberation fonts,
fontconfig configuration and license notices (including Noto Emoji's OFL).
The package manifest binds its digest and `freeze.py` retains it as
`browser-resources.tar`. Packaging enforces the kernel's 8 MiB limit. Current
Cxx startup embeds and installs these authenticated bytes before libc startup.
`initialize_native_resources()` runs before helpers/font access, sets Fontconfig's
configuration, and creates the shared font catalog. Native Application keeps
`/res` instead of recomputing a host installation prefix or replacing the shared
resource provider from its UI thread. Spark host tests are
`python3 -m unittest test_resources test_freeze` in this directory. The real
package/freeze check produced 6,737,920 bytes; retained Spark artifacts are
`target/ladybird-upgrade/{current-resources-host.log,current-resource-package.log,package-resources-1,frozen-resources-1}`.

Guest resource/font and frontend qualification passed in
`target/remote-evidence/spark-2/run.o5E6ZReu` (host `outcome.json`: success).
It checks three actual font families, generic sans resolution, parsed site rules
on initial and UI owners, plus existing page rendering/navigation/lifecycle tests.
The deployed desktop is still unchanged. The freezer also removes a previous
resource bundle when the next manifest has none, preventing stale unbound inputs.

## Verified behavior and ownership

The current C++/Rust engine runs in an x86 AluminOS guest. Executable fixtures
cover JS/ICU, resizable ArrayBuffers, scalar/SIMD Wasm, DOM events, layout and
GPU display-list rendering. Wasm JIT remains disabled pending executable-memory
and fault contracts. IndexedDB/Wasm agent roots are released before VM teardown;
RenderClock, stage and GC workers stop and join. Cancelled ResourceLoader handles
may outlive the VM without retaining its GC roots.

The actual WebContent and compositor services communicate over bounded native
IPC. The UI and WebContent have separate event-loop owners; compositor and Skia
stay on the embedding GPU owner. Native presentation retains PaintingSurfaces
and releases buffers on that owner after consumers finish. Qualification reads
pixels back; the presentation boundary itself requires no CPU pixel copy.
`NativeGpuPresentation` publishes the same-device VkImage to an embedding
consumer and returns each backing buffer only when that consumer retires its
lease. Resizing retains old images independently of the new backing catalog;
rejected admission releases ownership immediately. Shutdown drains consumers
before destroying the backend. Qualification covers real scene import, final
scanout pixels and consumer retirement, plus delayed leases, rejection and resize.
Connecting this adapter to desktop context/view identities and exact shell-frame
metadata remains part of frontend integration. Context unbinding and destruction
notify the native consumer and release its backing catalog while old read leases
remain valid; a late old-buffer release cannot release a rebound buffer.
A second simultaneous WebContent returns `EBUSY` because this address space
supports one Web VM. `NativeBrowser` opens additional tabs as independent
top-level traversables in its existing WebContent, with distinct initial opaque
origins and page/document identities. Mixing private and ordinary tabs in that
one client is explicitly rejected. Unsupported helper/options fail explicitly. This trusted
component transport does not provide process isolation.

`NativeBrowserView::configure_display` accepts desktop-provided screen and work
area rectangles, selected output identity and a finite positive refresh rate.
It validates the whole update before changing frontend state, then forwards the
topology to WebContent and the rate to WebContent/compositor through upstream
APIs. `run.SMVUAfst` on Spark qualifies a page moving between 720p/120 and
1080p/60 configurations through JavaScript `screen` dimensions and work areas,
and rejects malformed topology/rate updates without replacing accepted settings.
This tests metadata delivery, not hardware refresh or measured frame production;
the real desktop still needs to supply these values to the replacement frontend.
The OS side now exposes `aluminos_shell_display_v1` (`display-v1.h`): session
identity, geometry and selected raster refresh in millihertz, with zero rate for
unknown firmware timing. Immutable timing metadata is captured before handing
the device to its GPU owner. The existing shell snapshot includes these values.
Both Mind cycles in `run.p23QClAx` compare this ABI's results with the actual
programmed modes and repeated presentation (1920×1280/60 and 1920×1080/60).
That run still uses the January desktop. Seven metadata-validator tests and
49 harness tests pass on Spark; ordinary drag checks now finish when motion,
input and any requested shutdown evidence are complete instead of consuming
the full timeout. The changed early-exit path has host tests, not a new measured
hardware-duration result yet.

Display-list IPC snapshots frame properties at send time and retains immutable
Rust command storage through a typed native attachment. WebContent no longer
copies the tape into a shared buffer for each compositor update. The receiver
keeps context ownership and visual-tree epoch validation; the trusted native
attachment is not an untrusted-process transport. Snapshot relays retain only
the root storage owner. CPU qualification in
`target/remote-evidence/spark-2/run.HRjUr7M2/` verifies producer release, property
isolation, 512 relays, malformed attachment rejection, and cancelled-payload
destruction outside the channel mutex, alongside real frontend pixel checks.
The earlier `run.H2Sc1BB5` predates the cancellation assertion in its executable:
preserved source mtimes had left a stale fixture object; the later run explicitly
rebuilt it. Do not synchronize edits into an in-flight C++ build, and ensure
changed inputs get a new destination mtime when transferring older files.
Both A2000 cycles passed in `target/remote-evidence/mind/run.mfnMIh3b/`
(invocation `run-1793871548079396262-151004`), including actual GPU text,
WebContent/compositor pixels, native image leases, final scanout and shutdown.
Both host outcomes set rendering and presentation verification true. GPU entry
now initializes the resource catalog before page access and the later generic
entry reuses it; `run.xcKjoUUN` retains the preceding duplicate-provider failure.
These are component qualifications, not current desktop or FPS acceptance.

`NativeBrowser` and `NativeBrowserView` host the upstream Application and
ViewImplementation on a separate UI owner. They use ordinary WebContent mode,
the upstream navigation machinery and native presentation. Destroying a native
view explicitly discards its renderer page: retiring only the upstream UI object
does not close a page in the shared WebContent. The fixture requires buffer
retirement for closed tabs while another tab continues to resize and render.
The application
disables process coordination, spare WebContent, site isolation and SQL/disk
caches that this embedding cannot provide. Its temporary root uses private
permissions. The finite frontend fixture supplies one test font and an explicit
executable location; the deployed entry must supply its actual resources and
font catalog. Profile persistence, live HTTP navigation and the existing OS shell
are not yet integrated with this frontend.

The factory also accepts separate network and GPU loops, matching the desktop
owner layout. HTTP callbacks and backend destruction remain on the selected
network owner; the frontend fixture loads and resizes with separate owners.
`BrowserEventLoop` adapts the embedding BrowserOwner task queue to the current
Core API, with exact-nanosecond timers, coalesced cross-thread wakes and owner-side
cancellation. Other component threads retain their independent native loops.
Its standalone queue fixture verifies delivery, waits and shutdown; the kernel
ABI binding compiles, but live HTTP/input through it is not yet qualified.
Native component loops also expose an owner-installed wake hook and their next
absolute monotonic deadline. An external dispatcher can poll Core and combine
that deadline with its own work, retaining its epoch predicate across poll/wait.
The hook runs under the wake-state mutex and may only notify that dispatcher;
detaching waits for prior notifications to finish. `CompositorEventLoop` publishes
the deadline after each nonblocking pump and clears it on detach. Its kernel ABI
binding targets the dedicated GPU owner; that owner's wait selects the earlier
Core deadline or GPU completion poll. Terminal GPU retirement ignores obsolete
renderer timers. The deployed frontend does not yet instantiate this adapter.
`AluminOSCurrentLoopProbe` checks a separate dispatcher,
cross-owner delivery, 125,000 ns timers, cancellation, a forced poll/wait arrival
and detach. Final host outcome passed in
`target/remote-evidence/spark-2/run.XcjMIavB`, including adapter deadline publication
and detach. Kernel `browser-nvidia` compilation passed in `run.86uQfj50`; this
build is not a hardware runtime qualification. Three native deadline tests pass
with `cargo test --locked --manifest-path services/executor/Cargo.toml --test compositor_deadline`
on Spark. The failed earlier fixture which
attempted to reinstall Core's global manager remains in `run.WtYy9MQG`.

`NativeWebUI` explicitly grants the upstream JavaScript/IPC channel to one
loaded, trusted embedded document. It rejects ordinary network pages and duplicate
grants, checks document identity at both endpoints, and drops messages/replies
once navigation starts or that document retires. The executable frontend fixture
checks a JavaScript request/response and removal of the exposed object after
navigation. `NativeActions` forwards commands from that handler to an embedding-owned loop
and routes completion back to the UI. It limits outstanding requests to 32 and
bounds JSON depth, text and node counts without serializing payloads again.
Capability identities come from the trusted embedding, with rights checked by
the executor. Closing the channel retires local callbacks and joins the service.
The fixture checks ordering, queue exhaustion, denied capabilities, oversized
nesting and the complete JavaScript → UI → embedding → UI → JavaScript path.
Its executor is scripted; actual desktop window operations and the existing
shell API have not yet been connected.

Multiple hosted components can share the network/GPU loop. Each service captures
its own exit handler during initialization; stopping RequestServer does not stop
Compositor or the embedding loop. The lifecycle regression runs two concurrent
hosted services and verifies independent completion and owner-thread destruction.

The browser factory implements WebContent, Compositor, ImageDecoder and, when
given the network-owner backend, RequestServer lifetimes.
The current ImageDecoder service verifies synchronous/asynchronous PNG pixels,
malformed input, independent services and shutdown with pending jobs. JPEG XL
is disabled because its Rust decoder needs panic unwinding. Canvas2D is enabled;
WebGL context creation reports unavailable until an OpenGL backend exists.
Font providers retain an owned catalog and immutable file snapshots. Profile
creation/reopen uses filesystem capabilities with explicit permissions and umask.

Native libc pools have stable owners independent of TCB storage. Final thread
exit returns a pool for reuse; objects may still be freed by other threads.
Pool metadata/backing follows the concurrent high-water mark, not the number of
threads ever created. The real-frg regression tests 128 thread exits, late frees,
steady allocation count and exclusive simultaneous owners. This is bounded pool
reuse, not a claim that every free returns memory to the OS.

The native RequestClient receives immutable shared chunks with a four-slot,
64-KiB-per-slot credit window. Pausing/partial resumption withholds credit;
completion waits for consumption. Cancellation inside a callback drops retained
buffers, and excess chunks or a false successful total close the connection.
The producer must stop writing published chunks. The fixture verifies actual
cross-owner pointer identity as well as bytes. The real HTTP adapter is described
below; live browser navigation through it remains unverified.

`RequestService` implements the anonymous request data plane against an owned,
asynchronous `NativeHttpBackend`. It publishes four immutable shared buffers,
pauses the source at capacity, and retains at most one extra 64-KiB decoded batch.
Partial reads do not release credit. Cancellation/disconnection destroys source
operations; request IDs cannot be reused by late callbacks. Invalid methods and
headers close the connection. The standalone service rejects credentialed
requests; the browser control service retrieves cookies from the upstream
RequestControlClient and waits for response-cookie/HSTS storage acknowledgement
before publishing headers or body. Bound clients must use permitted site keys;
client IDs remain unique across native service instances. Control disconnection
cancels every owned source. Cache-only misses fail explicitly.
Navigation transfer leases retain at most the same four immutable chunks; a new
client reuses those buffers and the existing backend operation, without refetching
or copying the prefix. The source pauses until the lease is released, even if a
reader returns credits. Adoption preserves privacy/site boundaries and survives
source-client disconnect; stale credits and cancellation cannot reach the new
owner. Both active and completed responses can transfer, including back to the
same client. Cross-server export/import remains unsupported.
The seven ordinary service regressions use a scripted source with the real IPC service and
RequestClient, including active disconnect and a source violating the pause limit.
Two lease regressions cover live/finished transfer, partial readers, shared-storage
identity, rejected adoption/release and resumption after releasing retained data.
The factory accepts disabled disk caching and the OS resolver; unsupported
site-specific server, extra certificate, proxy and custom-DNS options fail
explicitly. A real control/client fixture exercises the factory across UI and
network owners, storage ordering, credential omission, cancellation during cookie
lookup and control shutdown with an active source. Its silent-source check uses
a test-only timer to observe admission; ordinary service delivery adds no polling.
`KernelHttpBackend`
implements the v2 ABI adapter and real response exports, with monotonic routing
identities, borrowed body delivery, copied header ownership and cancellation that
suppresses late callbacks. Its fixture injects a scripted ABI driver and covers
destruction during callbacks and deferred pause errors; it is not a live HTTP test.
Protocol discovery follows backend capabilities (the kernel currently supports HTTPS).

The kernel's opt-in `browser-stream-v2.h` ABI starts HTTP reads paused and gates
resumption on both consumer permission and retirement of the previous callback
batch. Its current implementation supports owner-local remote HTTP; SMP/local
routes explicitly reject admission. Streamed requests detach from shared TLS
tickets before the handshake because v2 does not yet carry a site-partition key;
legacy callers retain their existing resumption behavior. Real TLS handshakes
verify that detached connections and retries neither consume nor replenish shared
tickets (`target/ladybird-upgrade/http-abi-tls-host-1.log`). HTTP admission, pause
and cancellation tests pass in `target/ladybird-upgrade/http-abi-http-host-1.log`.
Flow state tests pass in
`target/ladybird-upgrade/http-flow-host-1.log`, and browser kernel cross-build
`target/remote-evidence/spark-2/run.wSM6qgVj/` passes. A live browser request through
this new ABI is still unverified. The underlying TCP/TLS pause/resume tests are in
`target/ladybird-upgrade/http-pause-host-3.log`.

Latest complete evidence:

- BrowserOwner loop adapter: `target/remote-evidence/spark-2/run.o31G7EO2/`,
  invocation `run-1793864695056691090-624380`: independent queue delivery,
  cross-owner wakes, sub-millisecond timer forwarding, worker timers,
  cancellation and discarded captures at quit. Build target
  `AluminOSCurrentLoopProbe`, package with `--probe loop`, then run the ordinary
  `cxx` case with the returned `ALUMINOS_CURRENT_ENGINE` manifest.
- CPU services/frontend: `target/remote-evidence/spark-2/run.qPns0g3F/`, invocation
  `run-1793866621253378737-989747`: upstream Application/ViewImplementation
  initialization, ordinary-mode HTTPS URL navigation through a scripted source
  with a response larger than the retained lease window, title, composed pixels before
  and after resize, three independent tabs sharing WebContent, continued rendering
  after closing both a secondary and the initial tab, and joined shutdown;
  concurrent hosted services with independent
  completion; control/client cookie and HSTS exchange,
  bounded response-body delivery, request-service and kernel-adapter lifecycles
  with scripted sources, four
  alternating WebContent owners, composed frames and image-decoder lifecycles.
  This is a CPU fixture, not deployment of the updated shell or a live network
  test. The later resource-bundle qualification above supplies the real font
  catalog and WebCompat rules; profile persistence remains unimplemented.
  The new libc filesystem capability exports return `ENOTSUP` without touching
  caller buffers; 26 host tests pass in
  `target/ladybird-upgrade/browser-frontend-abi-tests-2.log`.
- A2000: `target/remote-evidence/mind/run.mfnMIh3b/`, invocation
  `run-1793871548079396262-151004`: both host cycles passed. Each includes actual
  WebContent → compositor → GPU-surface pixel checks, native backing retention,
  native presentation leases through the scene and final scanout, unbind/rebind
  with an outstanding old read, Skia text/MSAA,
  NVK and physical Display retirement. This does not qualify the
  deployed frontend or browser FPS. The retained-scene capacity test busy-polls.
- Host validator tests: `target/ladybird-upgrade/context-retirement-validator-2.log`
  (48 tests, including QMP disconnect racing with process exit).
  Saved GPU evidence also passes `validate_current_presentation` and
  `validate_skia_result`; no extra VM is required to recheck these logs.

Failed runs remain in ignored per-invocation archives. `outcome.json`, not an
intermediate guest PASS, establishes complete host acceptance.

## Build and qualify

Build only on Spark 2. Use the isolated native mlibc/libc++ SDK under
`target/ladybird-upgrade/current-sdk`; keep the accepted browser SDK intact.
Runner-local commands:

```sh
python3 toolchains/cxx/current/prepare.py --work target/ladybird-upgrade/prepared-current
python3 toolchains/cxx/current/build-engine.py \
  --sources target/ladybird-upgrade/prepared-current \
  --sdk target/ladybird-upgrade/current-sdk \
  --work target/ladybird-upgrade/build-web \
  --rust-work target/ladybird-upgrade/rust-recipe \
  --graphics --web --page --gpu-page --browser \
  --skia-build target/ladybird-upgrade/build-skia --jobs 8
python3 toolchains/cxx/current/package-engine.py \
  --build target/ladybird-upgrade/build-web \
  --sdk target/ladybird-upgrade/current-sdk \
  --entry /home/crab/Projects/AluminOS-cxx-entry \
  --bridge /home/crab/Projects/AluminOS-libc-runtime-0058/evidence/allocator-bridge.o \
  --resources target/ladybird-upgrade/prepared-current \
  --output target/ladybird-upgrade/package-UNIQUE
```

Use the printed `absolute-manifest@sha256` as `ALUMINOS_CURRENT_ENGINE`, together
with `ALUMINOS_MESA_BUILD=1 ALUMINOS_SKIA_BUILD=1`, in the normal
`scripts/remote.sh build --target x86_64 --case mesa-nvidia` process. Transfer
that build's frozen FAT to Mind and run it using `ALUMINOS_VFIO_ESP`,
`ALUMINOS_SKIA_BUILD=1` and `scripts/remote.sh run --target x86_64 --case mesa-nvidia`.
The GPU-page package deliberately fails in a CPU-only invocation.
For IPC/component/network lifecycle changes, build the same configured tree with
`--target AluminOSCurrentServiceProbe` and package with `--probe services` into a
new output directory. Use that manifest with `scripts/remote.sh run --runner
spark-2 --target x86_64 --case cxx --timeout 30`. This short CPU-only guest runs the
actual service fixtures without initializing A2000; it does not verify display
or replace the GPU qualification after graphics changes.

The freezer verifies every archive against the manifest. Rust dependencies use
one native feature graph and local-exec TLS. Native anonymous buffers have owned,
fixed extents; address cages use reserve/commit/release rather than Linux syscall
emulation. The pinned font/data archives retain their licenses.

Compiler logs, receipts, package manifests and retained failures belong under
ignored `target/ladybird-upgrade/` on the runners. `test_freeze.py` covers input
tampering, `test_generated.py` concurrent generated-input publication and
`test_patch_tree.py` overlapping source patches. No tests or VMs run on the desktop.

### Real kernel browser entry (CPU integration)

`--probe browser` packages `AluminOSCurrentBrowserEntry`, which drives the current
WebView frontend through the kernel BrowserOwner event loop and real HTTPS
backend. Run its authenticated manifest with `scripts/remote.sh run --runner
spark-2 --target x86_64 --case browser-google --timeout 45` and
`ALUMINOS_CURRENT_ENGINE=/absolute/manifest.json@sha256`. The x86 Google profile
has a separate pinned 8 GiB contract; the legacy 512 MiB browser profile exhausted
resources while creating the current engine's 8 MiB pool-thread stacks.

`target/remote-evidence/spark-2/run.bdCbm7mI` retained a rendered real Google home
page with text, logo, icons and search box after fixing native ShareableBitmap
IPC to retain its owning buffer rather than duplicate a nonexistent fd. The
search-interaction validator remains **unverified**; this is not a passed full
browser gate. Bitmap lifetime/extent regressions and the service suite passed in
`run.uznSy9AP`. Neither run deploys the new engine to A2000. The entry currently
uses CPU presentation; the OS editor protocol, desktop shell and GPU integration
remain unfinished.

Native frame captures now travel with immutable display-list snapshots through
prepared frames, asynchronous GPU completion and native presentation. A capture
owns one release callback and retains view/revision/viewport metadata independently
of later producer changes. CPU regression `spark-2/run.2BQHwrSN` checks snapshot
replacement, relaying and balanced release. GPU regression `mind/run.P39OcaGM`
passed both cycles, including capture retention across resize, rejection, unbind
and shutdown (eight publications/eight releases). These checks qualify the
transport and consumer; the new frontend still needs to obtain real OS captures
before A2000 desktop deployment.

Frontend capture sealing is now wired through `NativeBrowserView::configure_frame`:
viewport and capture change in one WebContent message, rendering seals retain that
capture (including clock-lane clones), and a native frame batch delivers resources,
commands, scrolling and presentation together. The batch snapshots mutable list
properties, transfers owning references without serializing pixel storage, and
rejects a second consumption. `spark-2/run.lqkJUcDy` passed the real frontend test
for initial and resized pixels with their respective captures and balanced release.
The desktop entry now creates these captures on the OS owner before startup
and resize. Its integration is compiled, but not yet deployed on Mind.

The service factory can also host WebContent on the OS owner, preserving the
owner required by synchronous DOM/OS bindings. Compositor and HTTP owners must
be distinct from it; invalid configurations fail with `EDEADLK` before launch.
`spark-2/run.87lxcShW` passed the frontend suite in this configuration, including
streamed navigation, three tabs, capture sealing, resize and joined shutdown.
`OwnerHttpBackend` now provides the asynchronous handoff to a borrowed HTTP
backend on the OS owner. It limits active operations to 64 and queued response
data to 256 KiB per operation, pauses the source before exhausting that window,
and joins source cancellation during shutdown. Borrowed response bytes are
copied once at the owner boundary; this is not a zero-copy network path.
`spark-2/run.WRkictik` passed scripted kernel-driver cancellation, rejection and
overflow tests plus streamed frontend navigation with this adapter. The real
network/GPU desktop entry selects this configuration with `--desktop`; its
full shell startup and shutdown remain unverified.

Native GPU publications now retain independent lease state after presentation
shutdown. Closing the presentation detaches its release callback; later GPU
poll/release cannot access the destroyed presentation or backing-store manager.
The Vulkan device owner still drains all retained publications before device
shutdown. `mind/run.60ihYwI4` passed both A2000 cycles, including a regression that
destroys the presentation/backing stores before polling and releasing its image,
and the existing GPU pixel/scanout/retirement checks. This qualifies lifetime
handling, not current-engine desktop deployment or browser frame rate.

`NativeGpuFrameQueue` retains the latest publication per producer/view while the
OS consumer is busy, without copying pixels or polling GPU completion. Replacing
a frame preserves its queue position; admission is bounded to 64 slots and
rejection leaves ownership with the caller. Unbind/shutdown releases pending
images after queue mutations, permitting lifecycle callbacks to reenter safely.
`mind/run.F8rU42zU` passed both A2000 cycles, including synthetic capacity/ownership
checks and real GPU backing-store coalescing, retained backpressure, dispatch
ordering and retirement. `KernelGpuRenderer` connects this queue to native
scene admission; full current-engine desktop deployment remains unfinished.

GPU scene images now support bounded nested regions sharing the same publication
and retirement lease. The renderer adds the view origin to logical source
coordinates, and browser ingestion crops oversized backings to the captured
viewport without CPU pixels. Scene/desktop host tests (160 passed on Spark) cover
bounds, overflow, equality, clipping and retention. `mind/run.YeGVnWRF` passed
both A2000 cycles with final scanout pixel comparisons for the original image,
a nested offset region clipped by the output, and removal; uploads remain zero.
This does not establish current-browser shell integration or frame-rate acceptance.

The current browser entry owns a joinable compositor thread and a separate HTTP
proxy component. WebContent runs on the OS owner; frontend commands run on the
UI owner. Service shutdown precedes GPU retirement. Desktop startup and resize
carry native layout captures through the existing typed IPC. The shell adapter
no longer starts a second detached compositor. These entry paths compile on
Spark in both GPU and CPU configurations; this is not a desktop runtime pass.
The incomplete shell C ABI still prevents a current-engine desktop image build.

Browser packages explicitly bind `presentation=cpu|gpu` and include the GPU
archive only for GPU presentation. The freezer rejects missing modes and archive
mismatches, and the kernel build checks the selected image profile. Eleven
`test_freeze.py` tests passed on Spark. Build receipts and package validation
artifacts are under Spark `target/ladybird-upgrade/`:
`current-{desktop-capture,cpu-entry}-build.log`,
`current-presentation-manifest-tests.log`, and `frozen-current-desktop-entry/`.
The frozen package predates the final startup/resize capture wiring; it proves
packaging only, not the latest entry's runtime behavior.

`NativeShellDocuments` binds trusted shell windows to weak document references
on the Web/OS owner. Invocation uses upstream execution-context preparation and
microtask cleanup; navigation or explicit revocation denies further callbacks.
The actual entry uses it for shell creation/invocation/close, and keeps metadata
per native view. UI admission waits for frontend readiness before desktop startup
returns. Remaining shell IME, profile and retirement APIs still prevent full
desktop deployment. `spark-2/run.xT7NGv3U` passed the real frontend fixture with
live invocation, revocation inside the callback, duplicate-binding rejection and
rejection after navigation; its host `outcome.json` records success. This tests
the document binding, not the complete desktop entry. Entry compilation receipts
are under Spark `target/ladybird-upgrade/shell-entry-documents-*-build.log`.

Native key/pointer conversion is shared by the primary browser and shell-window
entry points. Focus and input use native view identities; closed IDs are rejected
before admission. Resize carries a fresh layout capture, and configure-ready
notifications remain pending under queue backpressure instead of being dropped.
Shell-state notifications invoke the active trusted document on the Web/OS owner.

`spark-2/run.x3o6lBNE` passed actual DOM keydown/keyup/wheel delivery and renewed
frame capture with unchanged viewport dimensions, including pixel comparison and
balanced capture release. The latter exposed a real missing presentation: native
metadata changes now request a frame through PageClient and bypass the compositor's
unchanged-pixels suppression. Existing backing-store damage tracking repairs a
stale selected buffer; an already-current buffer skips painting. Earlier failed
runs `run.7USqEw2t`, `run.bUYRxVLb`, and `run.sr71ZaTm` remain retained. This verifies
CPU-backed component behavior, not the full desktop deployment or GPU frame rate.
