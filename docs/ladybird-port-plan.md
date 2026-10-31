# Native Ladybird: implementation entry plan

Research: 2026-10-26. **Source-verified** below means inspected upstream source,
not compiled or exercised on AluminOS. **Proposed** means an untested port choice.
Scope: native aarch64 and x86_64, one address space and privilege level, existing
C/C++ recompiled against a direct-call libc personality; native LibWebView UI.
No Linux application runtime, guest browser, Wayland, substituted page or engine
rewrite. Builds and guest execution may use Spark 1/2/3 in isolated work directories.
The original research ran no builds, tests or VMs; the subsequent compile
evidence below is separate and ran only on Spark 2.

## Compiled closure — 2026-10-26

**Native binding continuation:** both targets now build full LibWeb (2,139
objects) and the native in-process LibWebView profile (eight objects), plus the
two-object native request adapter. This makes 25 Ladybird archives per target.
The frontend uses genuine Page/Client, VM, font, image decoder, cookie/storage
and CPU painting paths; host generators remain genuine pinned upstream tools.
No serialized endpoint, helper process or LibIPC archive is added. Web structured
clone keeps its web value algorithm, with owned in-process transferable port state.
Selected files and pixel frames use owned memory, not transported fds.

Both strict whole-archive links now leave only 108 libc-personality imports and
four (LibWeb) or nine (native LibWebView) browser-service imports. No other
compiler, POSIX or IPC gap remains in those inventories. This is **not runtime
execution**. Required allocation/TLS/startup/thread, filesystem/font/resource,
HTTP(S) and pixel services still need real parent implementations and execution
tests. Workers and WebSockets explicitly reject construction until their native
backends exist; WebGL stays unavailable. System IME/clipboard ownership follows
the frozen system interaction API through a reserved C binding; no Rust String/
Vec ABI, application IME or runtime keyboard support is claimed.

[Native component handoff](../personality/libc/BROWSER-NATIVE.md),
[ADR 0027](../adr/0027-native-browser-bindings.md), and
[native binding evidence](../toolchains/cxx/evidence/native-browser/README.md)
describe the interfaces, gates, provenance and checks.

The following records the **preceding 22-library CPU milestone**:

**CPU continuation:** both targets now produce 22 complete upstream archives,
adding LibGfx, LibHTTP and LibMedia. AluminOS explicitly disables WebGL; genuine
canvas bindings return null for unavailable contexts and omit WebGL exposure.
Four actual canvas/binding objects compile on each architecture. CPU raster and
path operations, image decoders/font formats, and selected FFmpeg software
codecs build from pinned sources. No GPU or successful playback is claimed.

At that milestone, full Web configuration stopped at typed worker endpoint generation, not ANGLE.
Whole Gfx/HTTP/Media links retain 108 personality imports plus respectively
11/2/6 existing IPC symbols, with no other unresolved helpers. Those methods
must be replaced at the typed owned-service boundary; adding a serialized LibIPC
implementation is not the native port. Full LibWeb/LibWebView were then unbuilt.
[Parent service seams](../personality/libc/BROWSER-SERVICES.md) and
[CPU evidence](../toolchains/cxx/evidence/web-cpu/README.md) record the next work.

The following records the **preceding 19-library milestone**:

Both native targets produced 19 genuine upstream archives: AK, CoreMinimal,
Core, FileSystem, Unicode, TextCodec, Regex, URL, Crypto, Syntax, GC, JS, Compress,
TLS, DNS, Threading, Wasm, XML and Database. LibJS contains 269 objects and
LibUnicode 19. Real ICU data, OpenSSL, SQLite, CPU Skia, font/shaping libraries
and static SDL compile against the AluminOS sysroot. No Linux target libraries
or predefined Linux identity are used.

Eight LibWeb syntax/entity objects and three TextEncoder/generated binding
objects compile; real host generators produce 1,093 binding headers per target.
These are explicitly partial OBJECT targets, not LibWeb.a. Full LibWeb and
LibWebView remain unbuilt. Full-Web configuration finds Fontconfig, native CPU
Skia and SDL, then fails at mandatory ANGLE. The smallest next platform seam is
an honest unavailable-WebGL mode across CMake, canvas context creation and
IDL/intrinsic exposure, or a real native EGL/GPU backend. CPU painting alone
does not remove this dependency. Gamepad startup, audio output and remaining
media/image codecs also require explicit supported/unsupported behavior.

Strict whole-engine links fail only on the existing 108 personality-adapter
imports, with zero other unresolved symbols. Whole CPU/font Skia and SDL each
leave 107 personality imports and zero others. These imports belong in the libc
personality adapter, never in kernel POSIX services. Native component transport
still requires typed owned calls/chunks; no LibIPC/socket service frontend was
implemented. No TLS startup, browser execution or HTTPS page has been demonstrated.

See [reproduction commands and source locks](../toolchains/cxx/BROWSER.md),
[archive/link evidence](../toolchains/cxx/evidence/browser/) and
[ADR 0020](../adr/0020-browser-engine-closure.md). The older source revision is
used for these builds but remains provisional pending IME and runtime acceptance.

## Proposed source pin — pending build and IME-backport validation

**Candidate: `197c851802f23cf956800d8dfe5083e18a424490` (2026-01-31)**.
This is the provisional compiled baseline, not a final browser acceptance pin.
[Candidate tree][pin], [dependency manifest][deps].
It has C++23 LibWeb/LibJS, CPU Skia painting, toolkit-independent LibWebView and
static service-library targets. Swift is optional; there is no Rust build in
this baseline. If adopted, freeze its vcpkg baseline
`2fa7118fb2ce0c27ab73e08ab1991f4cb67af880`, overrides and overlay ports together.
Do not replace those dependencies with today's system packages indiscriminately.

**Current upstream was also inspected**, at
`c39fe37c3b4c56854b80f7f5bb111a1544f51c2e` (2026-10-26). Its [Cargo workspace][now-rust]
contains engine, IPC, compositor and codec Rust crates; toolchain is 1.98.0.
Its [helper list][now-helpers] includes Compositor, AudioServer, MediaServer and
VideoDecoderServer in addition to WebContent, WebWorker, RequestServer and
ImageDecoder. This is materially more runtime/build integration than the older
C++ candidate. Choosing the older revision is an engineering inference to shorten initial
bring-up, **not a demonstrated working port or a claim of current web parity**.
It incurs an explicit IME-composition backport below. That tradeoff is unsettled:
both-target compile evidence and the backport's dependency scope must determine
adoption versus a newer revision. Commands and contracts below describe this
candidate; changing it requires rechecking them.

Local basis read: `docs/02-design-direction.md`, `docs/05-porting-layers.md`,
`docs/research/ui-architecture.md`, `docs/07-spark-runners.md`, `ROADMAP.md`,
ADR-0009/0010, `ui/scene/README.md`, and `kernel/src/heap.rs`. The current roadmap
and this task supersede old suggestions to use a Linux guest. Owned 4 KiB tables,
RAMFS and in-flight Rust unwind evidence do not supply a scheduler or libc.
The scene currently supports groups/rectangles, not browser bitmap nodes.

## Historical first-compile foundation

**Initial implementation unit (now completed):** add an AluminOS C/C++ sysroot
and platform branch, then compile upstream `AK` and `LibCoreMinimal` for both architectures. Do not
start with Qt, a full browser link or another renderer. Use mlibc's new-OS
sysdeps approach from the local porting design; its calls terminate in native
AluminOS services. That libc choice and its exact vendor revision still need
implementation validation.

Build host: CMake >=3.30, Ninja, Python 3, pkg-config, Clang/LLD with C++23
(candidate's `Meta/find_compiler.py` accepts Clang >=19 or GCC >=14), plus dependency
build tools including nasm for x86 codec assembly. Prefer one LLVM release for
both target sysroots. Host programs may run on the Spark's Linux build host;
no Linux code/loader is shipped into the AluminOS runtime.

Two-stage cross-build is already supported in
`Meta/Lagom/CMakeLists.txt`: cross builds import `LagomTools` instead of executing
target generators. Host tools include IPCCompiler and LibWeb bindings generators.
The closest existing recipe is `Meta/Lagom/BuildFuzzers.sh`'s tools/install stage.

```sh
# Candidate evaluation commands, NOT executed; source pin not yet adopted.
git clone https://github.com/LadybirdBrowser/ladybird.git ladybird
git -C ladybird checkout --detach 197c851802f23cf956800d8dfe5083e18a424490

# HOST_DEPS is the prepared host dependency prefix (at least simdutf/FastFloat).
cmake -S ladybird/Meta/Lagom -B build/lb-tools -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DLAGOM_TOOLS_ONLY=ON \
  -DINSTALL_LAGOM_TOOLS=ON -Dpackage=LagomTools \
  -DBUILD_SHARED_LIBS=OFF -DENABLE_SWIFT=OFF \
  -DENABLE_LTO_FOR_RELEASE=OFF -DBUILD_TESTING=OFF \
  -DCMAKE_PREFIX_PATH="$HOST_DEPS" \
  -DCMAKE_INSTALL_PREFIX="$PWD/build/lb-tools-install"
cmake --build build/lb-tools --target install -j8

# The toolchain files and target dependency prefixes must be implemented first.
for arch in aarch64 x86_64; do
  cmake -S ladybird/Meta/Lagom -B "build/lb-$arch-min" -G Ninja \
    -DCMAKE_TOOLCHAIN_FILE="$PWD/toolchains/aluminos-$arch.cmake" \
    -DLagomTools_DIR="$PWD/build/lb-tools-install/share/LagomTools" \
    -DCMAKE_PREFIX_PATH="$PWD/sysroots/$arch/usr" \
    -DCMAKE_BUILD_TYPE=Release -DLAGOM_TOOLS_ONLY=ON \
    -DBUILD_SHARED_LIBS=OFF -DENABLE_SWIFT=OFF \
    -DENABLE_LTO_FOR_RELEASE=OFF -DBUILD_TESTING=OFF
  cmake --build "build/lb-$arch-min" --target AK LibCoreMinimal -j8
done
```

This is a compile milestone, not an executable or browser acceptance command.
Toolchains must set a distinct `CMAKE_SYSTEM_NAME=AluminOS`, processor, Clang
target/sysroot, static-library try-compiles, target-only header/library/package
search and host-only program search. Point pkg-config exclusively at the target
sysroot. Explicit `LagomTools_DIR` remains a host-tool exception. Provide target
simdutf/FastFloat and a valid Threads package/pthread ABI even at this stage.
Do not define `__linux__` to bypass platform errors.

Initial port files: `AK/Platform.h`, `AK/StackInfo.cpp`, `AK/Random.cpp`,
`Libraries/LibCore/System.cpp`, `Process.cpp`, and platform CMake selection.
Supply C/C++ headers, compiler-rt builtins, libc++, libc++abi, allocation/new/delete,
TLS, static constructors and local-static guards. Match the kernel's calling
conventions; preserve FP/SIMD state when scheduling and disable x86 red-zone use.
Keep Ladybird's `-fno-exceptions`; its errors use ErrorOr. Rust's component unwind
proof does **not** prove recovery through arbitrary C++ frames or memory faults.

Then configure the top-level source with `ENABLE_QT=OFF`, `ENABLE_SWIFT=OFF`,
`BUILD_SHARED_LIBS=OFF`, `BUILD_TESTING=OFF`, `ENABLE_LTO_FOR_RELEASE=OFF` and
`ENABLE_GUI_TARGETS=ON` (the latter includes services, not just desktop toolkits).
Build `LibWebView`, `webcontentservice`, `requestserverservice`,
`imagedecoderservice`; add a native frontend/fused entry target in the port.
These service archives already exist upstream; service `ladybird_main` entry
wrappers must be renamed/refactored before linking together. Native target names,
toolchains and dependency feature gates are **new work**, not upstream switches.

## Dependency contract at the candidate revision

Authoritative closure: pinned `vcpkg.json`, `vcpkg-configuration.json`, overlay
ports, library `CMakeLists.txt`, and `Meta/CMake/{skia,fontconfig,ffmpeg,audio}.cmake`.
The baseline supplies unlisted transitive versions; preserve a resolved package
inventory when building. These are target libraries, not host shared objects.

| Required layer | Source-verified packages/contract; proposed initial choice |
| --- | --- |
| AK / JS / Unicode | FastFloat 8.1.0, simdutf 7.4.0, simdjson 4.2.4, ICU 78.1 (data + i18n + uc), libtommath 1.3.0. Build ICU data into the image or mount its data. JS interpreter needs no executable-memory JIT service at this pin. |
| Raster / fonts | Skia 144, HarfBuzz 10.2.0, FreeType through pinned transitive dependencies, Fontconfig 2.15.0, WOFF2 1.0.2. Keep Fontconfig with a small explicit font directory/config; bundle Latin and CJK fonts. CPU Skia is an existing paint path, not a replacement browser renderer. |
| Images / compression | libjpeg-turbo 3.1.1, libpng 1.6.50 + APNG, libavif 1.3.0 + dav1d 1.5.1, libwebp 1.6.0, libjxl 0.11.1 + Highway, zlib 1.3.1, Brotli; TIFF/zstd and other transitive packages follow the manifest. Keep the pinned codec closure initially rather than removing decoders piecemeal. |
| Network / storage / XML | curl 8.16.0, OpenSSL 3.5.3, SQLite 3.50.4, libxml2 2.13.8. LibWeb also links LibTLS/LibDNS/LibRequests; HTTPS requests run through curl/OpenSSL in RequestServer, not merely LibTLS. SQLite needs a RAMFS-backed POSIX or native VFS, including locking/truncate semantics. Persistent disk is not necessary for this gate. |
| Presently unconditional engine dependencies | LibWeb links ANGLE EGL/GLES, SDL3 3.2.28 and LibMedia/FFmpeg 7.1.1 even for CPU pages. Keep software FFmpeg libraries (avcodec, avformat, avutil, swresample); use existing unavailable-audio backend. SDL needs a target build without desktop drivers. `Services/WebContent/main.cpp` exits if SDL gamepad initialization fails: explicitly gate unavailable gamepads or provide successful no-device initialization. ANGLE/WebGL and GPU sources need an explicit target feature gate with normal unsupported-context behavior, or a real port; `--force-cpu-painting` alone does **not** remove their link dependencies. |

Proposed target manifest changes: CPU-only Skia (no Vulkan/DRM), no Qt, D-Bus,
libproxy desktop integration, PulseAudio or cpptrace; no WebGL/GPU for this first
desktop gate. curl may drop non-HTTP and HTTP/3 features; retain HTTPS, HTTP/2
(nghttp2 1.68.0), WebSockets and negotiated compression. Source manifest enables
more than this: these are deliberate build patches and still untested. Unknown
AluminOS vcpkg platform predicates will otherwise omit Skia/HarfBuzz/ANGLE while
including unwanted defaults; create explicit target triplets/overlays or build
the sysroot directly. There is no ready-made “minimal native Ladybird” preset.

## Native runtime adapters that genuinely block the goal

1. **Memory and ABI:** page-backed growable allocations, aligned allocation,
   owned native buffers and file views (mmap/munmap only where libc consumers
   require them); correct errno/TLS,
   atomics and C++ runtime initialization. `AK/StackInfo.cpp`'s unknown-platform
   fallback is invalid for GC: report each thread's actual stack bounds.
   `Libraries/LibGC/Heap.cpp` scans that stack. Its `NanBoxedValue.h` sign-extends
   x86 pointers but masks AArch64 pointers to 48 bits: allocate the JS/GC heap
   below 2^48 on ARM (prefer low canonical VA on both), not in the high-half
   kernel arena. This remains the same address space and privilege level.
2. **Scheduling:** real independently schedulable stacks, pthread create/join,
   mutex/condition/rwlock/once/TLS, monotonic timers and wait/wakeup. One CPU is
   sufficient initially; SMP is not required to make progress. GC/VM stay on
   their owning thread. `LibThreading/Thread.cpp`, `BackgroundAction.h`,
   `LibCore/EventLoopImplementationUnix.cpp` and `LibIPC/TransportSocket.cpp`
   demonstrate upstream threading assumptions, not required native transports.
   Native queued invocations use scheduler wakeups; a synchronous cross-component
   call must let its owning executor run. Fake synchronous threads deadlock.
3. **I/O personality:** descriptor lifetime/dup/close, open/read/write/seek/stat,
   directory enumeration, mapped resources, TCP/UDP sockets, poll readiness/hangup
   and errno behavior where external libc consumers such as curl need them.
   POSIX contracts stay inside the personality; they do not define native
   component communication. Socketpair, FD passing and poll are not the native
   service bus. epoll, a Linux syscall ABI, fork and `/proc` are not prerequisites. Existing
   unimplemented file/timezone watcher and process-statistics backends avoid
   inventing those services for the first page.
4. **Real HTTPS:** native NIC driver + IP/TCP/UDP/DNS, nonblocking connect and
   socket readiness, secure entropy, wall clock, certificate/resource access.
   `Services/RequestServer/ConnectionFromClient.cpp` uses curl multi socket/timer
   callbacks; `Request.cpp` uses `CURLOPT_CAINFO`; `Resolver.cpp` uses LibDNS.
   Configure the host DNS endpoint and bundle the host test CA with matching
   hostname/SAN. Disable disk cache with existing `--http-disk-cache-mode=disabled`.
   Do not disable certificate verification or use resource substitution maps.
5. **Resources and display:** load Ladybird `Base/res`, ICU data, fonts, CA and
   configuration through a read-only boot resource image plus writable RAMFS.
   Supply `Core::Resource`/StandardPaths lookups. Extend scene content with an
   owned bitmap surface, stride/format/lifetime and presentation acknowledgement;
   connect it to an actual native display driver. Implement pointer/key routing,
   window focus, resize and system text/clipboard services. None exists merely
   because the CPU scene crate builds.

## Process collapse: native typed calls and owned queued invocations

**Withdrawn:** the earlier generated IPC + socketpair/poll + serialized payload/
FD-transfer proposal. Even with queues in one address space, that retains a wire
protocol between native services. It breaks the owner's rule that native data
passes by ownership transfer, never by protocol. POSIX compatibility inside libc
does not authorize a native service bus. Do not implement that path.

**Feasibility:** source inspection identifies usable typed-call seams, but no
working native adapter exists. Keep existing C++ engine algorithms and component
roles (UI, WebContent, RequestServer, ImageDecoder). Generate typed interfaces
from the existing schemas, without wire encoding, message framing, numeric
endpoint dispatch or FD transfer. Same-executor calls may invoke methods directly
where ordering/reentrancy permit; cross-executor calls enqueue move-owned typed
invocations and owned result completions. Async methods must remain deferred
when callers rely on that behavior. Start with one renderer/no spare; workers
and additional renderers still need separate contexts.

**Inspected seams at the candidate revision:** [generator][typed-generator],
[connection API][typed-connection], [request-body handoff][request-handoff].

| Seam | Source-verified behavior → proposed native change |
| --- | --- |
| `Meta/Lagom/Tools/CodeGenerators/IPCCompiler/main.cpp` | Parser retains parameter types and sync/async intent. `do_message` emits encode/decode; `generate_proxy_method` calls `static_encode` for async calls; `build_endpoint` generates typed virtual handlers but encodes replies. Add a native generation mode emitting method interfaces, move-owned invocation captures and typed result objects. Keep schema names/types as input, not their wire format. Select it in `Meta/CMake/code_generators.cmake::compile_ipc`. |
| `Libraries/LibIPC/{Connection.h,Connection.cpp,Stub.h,ConnectionFromClient.h,ConnectionToServer.h}` | `post_message`/`try_parse_message` and `Stub::handle` are byte/message-buffer APIs; `send_sync` waits by endpoint/message ID. Add a native specialization above serialization using typed executor references, completion objects and component lifecycle callbacks. Replacing `Transport.h` alone cannot remove encoding. Existing typed service handler bodies are reusable; base-class constructors, proxy calls and response wrappers need adaptation. `ConnectionToServer::die` currently calls `exit(0)` and must become scoped shutdown. |
| `Libraries/LibCore/{EventLoopImplementation.h,ThreadEventQueue.h}` | EventLoopManager provides timer/notifier registration and `did_post_event`; EventLoopImplementation provides `wake`, `pump`, `deferred_invoke`. Implement native scheduling/wakeup there. Foreign socket readiness can feed the loop via the libc personality, but native invocations never become sockets or poll descriptors. ThreadEventQueue ownership/thread-safety details still need implementation validation. |
| `Libraries/LibWebView/{HelperProcess.cpp,Process.h,Process.cpp,ProcessManager.cpp,Application.cpp}`; service `main.cpp` files | Replace exec/PID/socket bootstrap with component creation and direct binding of typed peers. Bypass `LibCore/SystemServerTakeover.cpp` for native components. Pass typed service references instead of command-line socket FDs; scope environment, shutdown and context initialization. |

**Data ownership requires more than a generator switch:**

- Generator `Parameter::type_for_encoding` turns Vector/String/ByteBuffer into
  borrowed spans/views for immediate serialization. Those views cannot escape
  into queued calls. Change native call sites to move owned values, or transfer
  an explicit immutable ownership lease with a valid lifetime; never enqueue a
  borrowed caller stack/span. Upstream RefPtr and GC-managed objects are not
  automatically safe to share between executors. Preserve string validity checks
  as typed-boundary invariants, not decoder checks.
- `Services/RequestServer/RequestClient.ipc::request_started` carries an
  `IPC::File`; `Services/RequestServer/Request.cpp::inform_client_request_started`
  supplies a response pipe, and `Libraries/LibRequests/Request.cpp::ReadStream`
  adopts its FD. Replace this entire internal handoff with owned response chunks
  and typed completion/cancellation, including backpressure and end-of-stream
  ordering. curl retains external network sockets. Its borrowed write-callback
  bytes must be materialized into owned storage before queued delivery; that
  necessary copy is not serialization or a claim of end-to-end zero-copy.
- `LibGfx/ShareableBitmap.{h,cpp}` holds a RefPtr<Bitmap>, but its IPC encoding
  clones an anonymous-buffer FD. Native presentation instead transfers an owned
  surface/immutable frame lease and returns ownership on consumption. Implement
  native backing in `LibCore/AnonymousBuffer`/`LibGfx/Bitmap`; do not encode or
  decode bitmap metadata or pass descriptors. Prove producer/consumer lifetime
  and refcount/thread access before retaining existing wrappers.
- Replace socket/file fields in `Services/{WebContent,RequestServer,ImageDecoder}`
  schemas at the native binding layer: connect-new-client/worker return typed
  peer ownership, theme/image decode take owned buffers, file selection takes
  native file ownership. These are signatures and adjacent call-site changes,
  not numeric FD substitutes hidden in a new transport.

**State separation remains blocking.** A shared engine copy has process globals:
  `LibGC/Heap.cpp::s_the`, `LibJS/Runtime/VM.cpp::s_the`,
  `LibWeb/Bindings/MainThreadVM.cpp::s_main_thread_vm`,
  `LibWeb/Loader/ResourceLoader.cpp::s_resource_loader`, and
  `LibWeb/Platform/{FontPlugin,ImageCodecPlugin,EventLoopPlugin}.cpp` assume
  process-local state. Introduce an explicit component context inherited by its
  helper threads; move mutable singleton access into that context where needed.
  Plain `thread_local` on every global is insufficient for a component's worker
  threads. Audit remaining static registries during link/integration; this list
  demonstrates the blocker, not an exhaustive reentrancy proof.

**Unproven:** full call-site coverage, move-only ownership compatibility, queue
ordering, nested sync calls/reentrancy, cancellation during teardown, and which
refcounted objects require different ownership. A completion wait must schedule
the callee without blocking a required callback executor; arbitrary inline calls
can violate engine thread affinity. These need a focused implementation spike,
not an assertion that schemas alone make the port mechanical. The inspected
seams support this design without rewriting HTML/CSS/layout/JS algorithms, but
do not yet prove a complete process collapse. No standalone native protocol bus
or serialized fallback is part of the plan.

## Native frontend, IME and clipboard

Derive an AluminOS view from `LibWebView/ViewImplementation`; inspect the closest
small example `LibWebView/HeadlessWebView.{h,cpp}` and the input/presentation
example `UI/Qt/WebContentView.cpp`. Use them as API examples, not a headless-only
acceptance path. Wire viewport/coordinate conversion, zoom, mouse/key/scroll,
focus and callbacks. `on_ready_to_paint` and `did_allocate_backing_stores` expose
the real rendered bitmaps. `Services/WebContent/PageClient.cpp` selects SkiaCPU;
`LibGfx/PaintingSurface.cpp::wrap_bitmap` provides CPU raster backing. Use existing
`--force-cpu-painting`, map bitmap format explicitly into scene RGBA and release
or acknowledge frames only after presentation ownership is safe.

Clipboard is already a frontend seam: override
`LibWebView/Application.h::{clipboard_text,clipboard_entries,insert_clipboard_entry}`
with the system service. Preserve MIME representations; connect
`ViewImplementation::paste_text_from_clipboard` and `retrieved_clipboard_entries`.
Exercise copying between the browser and another native text surface, not only
inside one DOM field.

**IME tradeoff of the candidate:** Qt's `inputMethodEvent` forwards commitString as
a key event; it does not implement full preedit/composition. Do not describe that
as complete system IME. If this candidate is adopted, backport the current upstream [input-method contract][ime]
(`set_marked_text_from_input_method`, `commit_text_from_input_method`,
`unmark_text_from_input_method`, caret/surrounding-text state) through
`LibWebView/ViewImplementation.{h,cpp}` and
`Services/WebContent/{WebContentServer.ipc,ConnectionFromClient.h,ConnectionFromClient.cpp}`.
Current engine behavior is in [LibWeb/HTML/LocalNavigable.{h,cpp}][ime-engine]:
marked range, replacement, composition/input events, commit/cancel and focus/
navigation cleanup. Adapt that behavior to the candidate's navigable/editing code;
it is **not** a clean header-only cherry-pick. The native system IME owns the
candidate UI, delivers preedit/commit and consumes the caret rectangle. This
backport would be required work, with complexity unmeasured by this research.
That cost must be compared with the newer source's runtime dependencies before
adopting a source pin; the older revision is not mandated.

## Resource budget and implementation order

The actual bootstrap heap is 8 MiB. One 3840×2160 RGBA surface alone is
33,177,600 bytes = 31.64 MiB; front/back plus desktop output exceed 94 MiB before
DOM, JS, fonts or decoding. Enlarging the fixed bootstrap arena is not a browser
memory subsystem. Implement page allocation, mapping/reclamation and large
resource loading first; start the browser window at 1280×720.

**Planning allocations, not measurements:** provision 4 GiB guest RAM per target,
with 1–2 GiB available for browser allocations; reserve 512 MiB–1 GiB of boot
resource capacity (code, ICU, fonts, assets; embedded resources also consume RAM).
Allow 50–100 GiB runner storage for source, dependency sources, two sysroots and
build trees, and 32–64 GiB build RAM with bounded parallelism/LTO off. Measure the
stripped link and actual resource manifest before fixing the boot-image limit.
Persistent filesystem and GPU acceleration can wait; volatile resources cannot
be assumed to fit in 8 MiB.

Sequence for the next implementation:

1. C ABI/sysroot + AK/LibCoreMinimal archives on both targets; page allocator,
   low-address GC heap, scheduler/TLS and resource mount. No browser port can
   bypass these contracts.
2. Grow to CPU dependency closure and LibWebView/service archives; implement
   component launch/contexts, native typed bindings and ownership-transfer queues.
   Link the native frontend; remove internal response-pipe and bitmap-FD paths.
3. Native display/input + bitmap scene integration; native network/curl/OpenSSL
   + CA/time/entropy. Render an actual host HTTPS response through LibWeb.
4. System IME composition (backport if the older candidate is adopted) and clipboard bridge; complete both-target
   visible interaction gate, then optimize or add optional browser features.

Acceptance to implement later: a host on Spark 2/3 serves HTTPS HTML/CSS/JS and an
image with a per-run token. On **both architectures**, the visible native window
shows that token, follows a link, executes a DOM update, scrolls/resizes, composes
non-ASCII text with preedit/commit/cancel and copies/pastes through the system
clipboard. Host access records and the changed rendered page establish genuine
network loading. A successful archive build, screenshot fixture or in-memory
HTML string does not establish this outcome.

[pin]: https://github.com/LadybirdBrowser/ladybird/tree/197c851802f23cf956800d8dfe5083e18a424490
[deps]: https://github.com/LadybirdBrowser/ladybird/blob/197c851802f23cf956800d8dfe5083e18a424490/vcpkg.json
[now-rust]: https://github.com/LadybirdBrowser/ladybird/blob/c39fe37c3b4c56854b80f7f5bb111a1544f51c2e/Cargo.toml
[now-helpers]: https://github.com/LadybirdBrowser/ladybird/blob/c39fe37c3b4c56854b80f7f5bb111a1544f51c2e/Meta/CMake/ladybird_helper_processes.cmake
[ime]: https://github.com/LadybirdBrowser/ladybird/blob/c39fe37c3b4c56854b80f7f5bb111a1544f51c2e/Libraries/LibWebView/ViewImplementation.h
[ime-engine]: https://github.com/LadybirdBrowser/ladybird/blob/c39fe37c3b4c56854b80f7f5bb111a1544f51c2e/Libraries/LibWeb/HTML/LocalNavigable.cpp

[typed-generator]: https://github.com/LadybirdBrowser/ladybird/blob/197c851802f23cf956800d8dfe5083e18a424490/Meta/Lagom/Tools/CodeGenerators/IPCCompiler/main.cpp
[typed-connection]: https://github.com/LadybirdBrowser/ladybird/blob/197c851802f23cf956800d8dfe5083e18a424490/Libraries/LibIPC/Connection.h
[request-handoff]: https://github.com/LadybirdBrowser/ladybird/blob/197c851802f23cf956800d8dfe5083e18a424490/Libraries/LibRequests/Request.cpp
