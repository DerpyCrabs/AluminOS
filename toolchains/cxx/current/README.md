# Current Ladybird port

`source.lock` pins the DerpBird engine fork at `032f4b1c8cc1bdc69983c5973b328384054903ed`.
The same current engine, shell and native runtime build for x86_64 and aarch64.
Compiler ABI and graphics backend are separate inputs. Mind uses NVIDIA
passthrough; Sparks use ARM KVM and virtual graphics. The January engine and
workload-specific images are retired.

## Build and run

Use the shared runner from the desktop:

```sh
scripts/remote.sh build --machine spark-3
scripts/remote.sh run --machine spark-3 --case browser
scripts/remote.sh build --machine mind
scripts/remote.sh run --machine mind --case browser
```

The runner prepares the SDK, builds the complete system, authenticates its
libraries and resources, and publishes on the selected machine. Build-time
manifest selectors and component flags are internal interfaces. Runs select
applications from the published image and use transaction copies of its persistent
root; only successful host validation commits state.

Read `target/remote-evidence/<machine>/latest.json` and its linked report before
repeating a guest run. Check the engine revision in guest startup evidence,
rendered interaction, final host validation and ordinary shutdown. Completion
requires the affected full workflow on both architectures from the same changed
sources; a successful package or old report does not qualify a new image.
Do not synchronize sources into a live build tree.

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
  frame properties. CPU presentation supplies pixels to the virtual scanout;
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

## Device qualification and retained evidence

NVIDIA video qualification uses the same published system:

```sh
ALUMINOS_VFIO_BROWSER_VIDEO=1 ALUMINOS_VFIO_DRAG_SECONDS=1 \
scripts/remote.sh run --machine mind --case browser --timeout 120
```

The timeout is a ceiling. The host drives playback controls, checks completed
scanout pixels and sends ordinary Ctrl+Alt+Delete for joined shutdown. The default
two cycles also exercise startup after GPU teardown; `ALUMINOS_VFIO_CYCLES=1`
selects a single diagnostic cycle.

Historical measurements and failures remain under `target/remote-evidence/` and
at their reported remote paths. The previous chronological notes remain in Git:

- `mind/run.RIi7mgpG`: 4777 distinct images in 4799 completed compositions over
  40 seconds (119.42 images/s); this did not establish sustained 120 FPS.
- `mind/run.pnpfuQHo`: two short H.264 playback cycles with pause, seek, replay,
  pixel validation and GPU teardown; decoded frames remained on the GPU.
- `mind/run.Rt5bT3tv`: short H.264/AAC interaction with HDA PCM/link progress and
  joined shutdown. It did not establish fullscreen cadence or long-run A/V sync.
- `spark-2/run.bdCbm7mI`: historical CPU rendering succeeded, search interaction
  failed. Historical Spark component reports used the former runner and do not
  establish native ARM acceptance of the current system.

Full application UI/feed and editor/IME integration, sustained display cadence,
long playback and A/V synchronization require their own end-to-end verification.
Hardware audio uses an exclusive active lease; simultaneous outputs still need
shared mixing and latency negotiation. These are implementation work items,
not reasons to restrict shared functionality to one CPU architecture.
