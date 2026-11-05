# Current Ladybird migration

`source.lock` pins upstream `51ef0d743ceca25863847f8cea208c1c6f7031ce`,
selected at the start of the November 2026 upgrade. Dependencies include ICU 78.3
and the Skia 148 revision required by that Ladybird. The existing browser
packaging recipes still use the January baseline until frontend integration
passes; compiling this directory does not update the deployed browser.

## Verified behavior

The current C++/Rust engine runs inside an x86 AluminOS guest. Executable fixtures
cover JS and ICU, resizable ArrayBuffer preservation, URL/PNG, bounds-checked
scalar/SIMD Wasm and traps, DOM events/mutation, layout and display-list recording.
Teardown drains owned callbacks while their VM is alive and joins stage/GC
workers. Wasm JIT remains disabled pending executable-memory and fault contracts.

On A2000, the actual current LibWeb display list is rendered with Skia 148 Ganesh
Vulkan. Pixel checks cover text/background, MSAA masks/paths, image orientation,
owned immutable GPU publication and bounded surface reuse/resize. Readback is
confined to the qualification oracle. Normal publication retains the surface
until its consumer releases it; it does not read pixels into a CPU buffer.

`--browser` also builds the current compositor state/controllers. Its
`BackingStoreManager` can publish retained native GPU surfaces directly.
Qualification verifies two occupied buffers block reuse, release permits reuse,
old surfaces retain their pixels across resize, and stale buffer IDs are rejected.
The browser frontend, 720p120 performance and hardware video decode remain
unfinished. The retained-scene benchmark measures busy-poll capacity, not browser
FPS or production CPU efficiency.

Native IPC uses bounded, owned control queues rather than local sockets. Shared
buffers retain their allocation without copying its bytes; transferred endpoint
capabilities invalidate their previous owner. The executable fixture checks
cross-thread ordering, EOF after the last message, cancelled stale notifications,
queue saturation and rejection of forged buffer sizes/wrong attachment kinds.
This is a trusted in-address-space component transport, not process isolation.

Component event loops own their timers and queues per thread. Native monotonic
condition waits preserve fractional-millisecond deadlines; cross-thread posts
wake the target owner. The fixture additionally performs 64 roundtrips between
two live loops, starts a fractional-millisecond timer and joins the worker.

LibWebView's `ProcessManager` now accepts an embedding-supplied native component
factory. Components own their service loop and shutdown on their worker; exit
callbacks run once on the frontend owner and are cancelled with their handle.
Native children have unique upstream child IDs and no fabricated PIDs. Forceful
termination remains explicitly unsupported; normal teardown is cooperative.
The executable fixture verifies actual manager registration/removal, channel
closure, stop requests, late/cancelled callbacks and initialization failures.
A component can also be hosted on an existing loop owned by another thread.
Its exit retires the service without quitting that embedding loop; the parent
continues pumping until dependent services stop. The fixture checks owner-bound
construction/destruction and rejects a same-owner start that would deadlock.
The embedding still needs to install the real browser service factories.

Latest accepted GPU/backing-store/IPC/component-lifecycle run:
`target/remote-evidence/mind/run.lGiMN5Fw/` (invocation
`run-1793844095711226922-148637`), both complete host cycles successful.
Current page pixel evidence: `target/ladybird-upgrade/current-gpu-page.png`.
Earlier successes and failures remain in ignored per-invocation evidence;
`outcome.json`, not an intermediate guest PASS, establishes host acceptance.

Native VM teardown cancels outstanding ResourceLoader requests and closes their
clients after retiring DNS/WebSocket callbacks. Handles retained by a consumer
can outlive the VM without retaining GC roots. Two consecutive VM lifetimes,
including a direct RequestClient request, pass in the service fixture:
`target/remote-evidence/spark-2/run.3Q2ZMJmF/` (invocation
`run-1793842212109610513-596043`), final host outcome successful; guest phase 13.2 s.

The actual upstream WebContent service now creates documents over native IPC,
runs JavaScript, performs CSS layout and returns DOM inspection. Disconnect
retires pages, the VM and stage workers without exiting the embedding. Launch
flags configure the actual upstream plugins; unsupported options return `ENOTSUP`.
IndexedDB and WebAssembly release their thread-local agents and GC roots before
heap teardown. The CPU service
fixture verifies embedding → worker → embedding lifetimes, layout, DOM, internals
flag isolation, WASM module/memory growth and EOF shutdown in
`target/remote-evidence/spark-2/run.OvQrIBKC/`
(full host outcome successful). Stage identities are reused, but each VM owns
fresh joined workers; the previous paint sink is released before restart.

The upstream compositor service owns its control, WebContent and presentation
connections and closes them before retiring its state. The short service probe
creates and binds a context twice, checks EOF on both dependent channels and
joins both workers. Canvas2D remains available; WebGL context creation explicitly
reports unavailable until an OpenGL backend is installed (no GL entry-point
stubs). Native font providers retain a shared catalog and the broker directly,
without a catalog file or IPC worker. File-backed fonts use owned read-only
snapshots; the fixture verifies later writes cannot change an existing view.
These checks, catalog validation and retained font ownership pass in
`target/remote-evidence/spark-2/run.KJ0SDQwm/` (invocation
`run-1793845665382267788-1255714`). This qualifies services, not frontend navigation
or frame rate.

The native browser factory starts WebContent on a dedicated worker and hosts the
compositor on the embedding GPU owner. UI and WebContent must have different
owners from the compositor because upstream makes synchronous IPC calls. A second
WebContent launch returns `EBUSY` while the single native Web VM is alive. Helper
launch bypasses executable discovery and uses ordinary LibWebView child records;
unsupported service types return `ENOTSUP`. The font provider and borrowed GPU
device must outlive their children. Backend creation runs on the GPU owner.

`target/remote-evidence/spark-2/run.Z1tQRcsl/` verifies actual HTML/JS/layout,
concurrent-WebContent rejection, and two compositor lifetimes launched through
LibWebView from a UI worker onto the embedding owner. Full host validation passed
for invocation `run-1793846688692927067-1447131`. This still qualifies service
integration, not deployed frontend navigation or frame rate.

The ImageDecoder service uses current upstream PNG/JPEG/GIF/WebP/AVIF codecs and
an owned worker pool. Disconnect cancels pending jobs and joins the pool before
the owner loop dies. Separate services have separate connection registries. Wuffs
0.3.5 is pinned and retains its license. JPEG XL is not enabled: its new Rust
decoder requires the panic-unwind contract absent from this native runtime.

`target/remote-evidence/spark-2/run.8SNfQZKz/` verifies PNG pixels through synchronous
and asynchronous IPC, malformed input rejection, concurrent service independence,
and retirement with queued work, twice. Invocation
`run-1793847389040043074-1582983` passed full host validation. This also regresses
TCB registration exhaustion: native worker creation now reaps completed scheduler
handles before admitting another TCB; merely joining pthreads had left those
registrations until component exit. The preceding failing runs remain archived.

Native profile directory creation now uses filesystem capabilities, including
relative CWD resolution and parent permissions. Owner-mode and umask translation
remain explicit; unsupported group/world grants fail. The upstream
`WebView::Profile::create` creates and reopens its real directory layout in
`target/remote-evidence/spark-2/run.VDxysrpV/` (invocation
`run-1793848081270030995-1712104`, full host validation passed). Native filesystem
and libc host tests also pass; transcript: `target/ladybird-upgrade/profile-host-tests.log`.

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
