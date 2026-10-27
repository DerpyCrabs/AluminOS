# Historical native browser service seams — CPU build

**Superseded by [BROWSER-NATIVE.md](BROWSER-NATIVE.md) and
[ADR 0027](../../adr/0027-native-browser-bindings.md).** Full LibWeb and the native
in-process LibWebView now compile on both targets with concrete typed adapters.
The text below preserves the earlier 22-library seam inventory and its evidence;
its blocking/build-status statements describe that earlier milestone.

This is a **port seam inventory**, not an implemented service ABI. The frozen
108-function libc personality C FFI is unchanged. Implement its fd/errno-facing
adapters inside the personality; never export those concepts as kernel or UI
services. The browser interfaces below need typed owned calls backed by the
parent's native memory, work/thread and resource services.

## Exact first blocking seam

`Meta/CMake/code_generators.cmake::compile_ipc` now rejects AluminOS rather than
running the serialized endpoint generator. Both full LibWeb configurations stop
at `Libraries/LibWeb/Worker/WebWorkerClient.ipc`. Full LibWebView similarly needs
the UI/WebContent endpoint and helper bootstrap port. No empty endpoint headers,
LibIPC library or success-returning transport has been substituted.

| Existing pinned source/API | Native replacement obligation |
| --- | --- |
| `Worker/WebWorkerClient.h`: `did_close_worker`, `did_request_cookie`, `request_worker_agent`, `clone_transport` | Typed lifecycle notifications, cookie result and a move-owned worker endpoint/capability. The worker agent result must not be `IPC::File` or a socket fd. |
| `Worker/WebWorkerServer.ipc`: `start_worker`, `close_worker`, `handle_file_return` | Own the URL/name/settings and transferred MessagePort endpoint until the scheduled call runs. Deliver resource results as owned memory/resource capabilities and typed errors, not `(errno, fd)`. |
| `HTML/StructuredSerialize` and `TransferDataEncoder` | Preserve JavaScript structured-clone and transferable semantics. These web algorithms are not permission to encode the native service invocation into a byte queue. Adapt the owned MessagePort/service boundary separately. |
| `LibRequests` request client and RequestServer endpoints | Typed request metadata and cancellation, owned response/body chunks with explicit consumption/lifetime, typed completion/error callbacks. Parent supplies network/TLS/resource work below this adapter; no socket frontend between components. |
| `LibGfx/ShareableBitmap`, `BitmapSequence`, LibMedia frame transfer | Move/retain actual pixel memory with dimensions, stride, format, alpha/color metadata and ownership. Replace anonymous-buffer fd cloning and IPC file serialization. Do not copy fd semantics into a renamed native handle. |
| `LibWebView` UIProcess and WebContent endpoint schemas/helper startup | Bind UI/content capabilities and deliver typed input/navigation/painting calls. Native scheduler handoff owns captures and cancellation; completion goes back to the owning engine event loop. No helper Linux process or serialized LibIPC channel. |

These interfaces must define when ownership moves, which engine thread receives
callbacks, and how endpoint closure cancels pending callbacks. Those are required
by the existing object lifetimes, not a new kernel POSIX interface. Concrete
method implementations and the native endpoint generator remain work to do;
this file does not claim they are frozen or implemented.

## Compiled CPU boundaries

Both targets now have genuine LibGfx, LibHTTP and LibMedia archives. Their strict
whole-archive links have 108 personality imports plus respectively 11, 2 and 6
legacy `IPC::` symbols. They have **no remaining GPU, codec, POSIX or compiler
helper gap** in the audited closure. The serializers are existing upstream
library methods, not a newly implemented service frontend. These unresolved
methods must be removed/replaced at the typed boundary; do not resolve them by
adding LibIPC to obtain a superficially successful native link.

WebGL/WebGL2 constructors and implementation are absent in the AluminOS CPU
configuration. Canvas requests return the real nullable result without changing
context mode; 2D continues through upstream code. CPU Skia provides real raster
pixels and path operations. GPU-only YUV image conversion remains unavailable;
this milestone is not a video presentation claim. Upstream audio creation returns
`Audio output is not available for this platform`. SDL physical gamepad startup
still needs its explicit unavailable-feature gate before WebContent is runnable.

The parent can independently integrate a small real AK/JS component after the
existing allocation/TLS/constructor contracts are fulfilled. No new browser
compile artifact establishes TLS startup, runtime execution or an HTTPS page.
