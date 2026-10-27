# Native browser component handoff

This is an archive/adapter milestone, not a booted browser. Use the pinned
Ladybird `197c851802f23cf956800d8dfe5083e18a424490` (the older provisional pin), LLVM 19.1.1, existing
mlibc/libc++ sysroots and the existing dependency locks. No new third-party
download is needed for this continuation. Do not rerun the bootstrap over the
patched source tree. `browser-prepare.py` preserves it and recognizes the latest
patch layer; `browser-patch-check.py` reconstructs patched files separately from
the original downloaded archives.

## Parent service boundary

[`browser-v1.h`](browser/include/aluminos/browser-v1.h) is the personality/native
service C binding. Ten imports provide the minimum service surface (seven queue/owner, two network, one present):

- `assert_owner_thread`: enforce the one engine/GC owner.
- `enqueue`: thread-safe adoption of a typed callback capture; run and destroy on
  the engine owner, never inline. Other threads transfer ownership and stop
  touching the capture. Shutdown destroys unrun captures exactly once.
- `enqueue_after` / `cancel_task`: owner-thread delayed tasks, nonzero opaque
  tokens, exactly-once ownership and cancellation. Timer callbacks may restart
  or cancel themselves; both adapters protect that case.
- `dispatch_one` / `request_quit` / `quit_requested`: returning native event pump,
  irreversible component quit request, and owner-only 0/1 quit query. Ordinary
  quit never exits the owner or abandons a C++ stack. At an outermost safe
  boundary, dispatch retires queued captures without running them; nested dispatch
  returns without destroying captures underneath an active callback/destructor.
  Stop/join producers and dispatch once more before releasing capture dependencies.
  Queue quit is permanent and does not itself close the view, release GC roots,
  destroy the VM or stop rendering threads.
- `request_start` / `request_cancel`: real HTTP(S) service work. Copy borrowed
  request descriptors before returning; complete through the three exported
  response functions, in order on the owner thread. Never complete inline.
  Cancelling an unknown/already-completed ID is harmless. IDs are never reused.
  No fd or errno crosses this interface. Cache mode 5 requires a cache hit or
  an error; it must not silently become an ordinary network request. Native TLS
  verification and decoding must be real, with failures propagated.
- `present`: consume an immutable owned BGRA8888/premultiplied snapshot, explicit
  format/alpha tags both 1, actual width/height/stride. Release on the engine
  owner even on rejection/shutdown. A compositor may read the snapshot on another
  thread; it must not mutate it or release it there. No anonymous-buffer fd.

These imports do **not** replace the existing 108 `aluminos_libc_v1_*` C FFI
adapters. Those remain inside the libc personality, backed below by typed native
memory, filesystem and thread services. No kernel POSIX interface is authorized.
Their allocator, TCB/TLS, native thread and startup requirements remain mandatory.
The upstream rendering thread still needs real thread creation/synchronization;
the worker feature gate does not make required compositor thread operations
optional. No user address space, syscall trap or Linux loader is involved.

## Quit integration

The queue runtime's seven exports must be wired with the revised adapters as one
contract. Web `quit()` first calls `Core::EventLoop::current().quit(0)` (upstream
pending-job cancellation/local exit semantics), then requests permanent native
queue quit. Core `exec`, `pump` and `was_exit_requested` observe both local and
component exit; ordinary execution returns its local exit code to its caller.
A pre-existing component quit is also drained before `exec` returns. Local Core
quit alone does not irreversibly stop the component.

`spin_until` checks Core/component quit **before** evaluating its predicate.
If interrupted, it reaches `VERIFY_NOT_REACHED`: an explicit unsupported terminal
boundary, not successful predicate completion or graceful cleanup. This special
case must not become an ordinary dispatcher/owner exit hook. Supporting orderly
termination while a nested browser operation is suspended remains separate work.

Parent-managed pumps (including the count-bounded browser-entry pump) must query
`quit_requested` after pumping and stop normal browser work when it becomes 1.
Do not restart the queue. Close the view and release other state in the parent's
chosen shutdown order, stop producers, then perform the final retirement dispatch
while callback dependencies and code are still alive. Never release captures on
a producer thread. The Rust runtime tests are separate from this C++ compile/link
milestone; no browser execution is claimed here.

The exact source layer is `toolchains/cxx/browser-quit/native-quit.patch`, with
before/after pins. `browser-prepare.py` copies the authoritative adapter tree then
applies/verifies that layer. For this continuation use its targeted build recipe:
only CoreLoop.cpp.o and EventLoop.cpp.o in a copied LibWebView archive are rebuilt.
The old archives are preserved; no full-engine build is necessary.

## Concrete C++ component path

`browser/Engine.h` supplies `initialize_engine(font_provider, palette, screen,
view_id)`. It installs the native Core/Web event adapters and image decoder,
then the genuine upstream font plugin, main-thread VM and ResourceLoader,
creates a real Page and about:blank top-level traversable, and returns a GC root
for the native PageClient. This currently supports one engine/view lifetime.
The caller supplies and installs a real font provider in Gfx::FontDatabase;
it must outlive the VM. The palette, fonts and `/res` resources must actually
exist. Missing fonts are not replaced with invented successful rendering.

Keep the returned GC root alive. `view->page().load_html(...)` enters the real
HTML/JS navigation path; `view->page().load(url)` enters the real ResourceLoader
request path. `resize()` updates the genuine traversable viewport and rendering
task. The native PageClient retains live backing stores and clones the completed
frame before `present`, so later rasterization cannot modify a presented snapshot.
`close()` is immediate component-view teardown, destroys the traversable and
clears local callbacks; it is not a user-facing beforeunload dialog flow.

LibCore deferred invocations (including compositor completions) use the same
typed native owner queue. Core timers use native delayed tasks, not Unix wake
pipes. The manager supports this one engine owner and nested owner loops; it
does not provide general per-thread application loops. FD readiness notifiers
are intentionally unavailable and fail if called, rather than registering an
event source which never fires. Process signal registration fails. Adding a
feature that requires these needs a typed native event source, not an IPC socket.

In-process image decoding uses the genuine Gfx decoders with owned encoded bytes,
real frames/color space and propagated errors. Cookie/storage jars are genuine
upstream transient implementations; persistence is not claimed. Cookie-change
events call the engine directly. File selection transfers owned ByteBuffer data;
the file-browsing frontend returns ENOSYS inside the personality until an owned
resource adapter is integrated. HTTP(S) navigation is separate from that gate.

Workers/SharedWorkers reject construction until an agent scheduler and global
environment lifecycle exist. WebSockets reject construction until a real native
WebSocket backend exists. WebGL remains unavailable/null under the prior CPU
configuration. These gates must be removed only with working implementations;
none simulates feature success. JavaScript MessageChannel/structured clone stays
real: clone value bytes are web semantics, while transferred port states and
pending messages are owned in-process objects. Nested stream transfers retain
their owned port side lists in order. No service message is serialized with it.

## System interaction reservation

[`interaction-v1.h`](browser/include/aluminos/interaction-v1.h) and
[ADR 0027](../../adr/0027-native-browser-bindings.md) map the frozen
[`services/interaction`](../../services/interaction/README.md) contract.
Parent owns the Rust glue. Focus/commit/cancel/key/clipboard commands are direct,
synchronous operations: apply ordered edits and release their owned batch before
yielding or changing selection. Copy/Cut consume actual selection text. Preedit
is transient display, never inserted as document content. Old-session focus
cancellation is deliberately handled even after token invalidation.

The browser editor/preedit application remains to be connected when driver input
is available. No app IME, Rust String/Vec ABI, queued edits, CJK support or runtime
keyboard claim is introduced by these declarations.

## Reproduction

Only Spark 2 (`spark-a862`), isolated `~/Projects/AluminOS-cxx-entry`, at most eight
jobs. Upload the recipe trees without replacing `native-source`. Then run:

```sh
python3 recipe/toolchains/cxx/browser-prepare.py
python3 recipe/toolchains/cxx/browser-patch-check.py
bash recipe/toolchains/cxx/browser.sh native-browser aarch64
bash recipe/toolchains/cxx/browser.sh native-browser x86_64
python3 recipe/toolchains/cxx/native-browser-audit.py aarch64
python3 recipe/toolchains/cxx/native-browser-audit.py x86_64
bash recipe/toolchains/cxx/interaction-abi-check.sh
```

Strict inventory links intentionally fail on unresolved parent imports. They use
whole archives with `--no-undefined`, without section GC or suppression. A later
boot consumer can select its relevant closure; that does not turn this milestone
into proof of native execution. Evidence lives under
[`toolchains/cxx/evidence/native-browser`](../../toolchains/cxx/evidence/native-browser/).

The clone-codec extractor preserves BSD-2-Clause upstream notices. It copies
only pinned value codecs used by the unchanged web structured-clone algorithm;
File, AnonymousBuffer, shared-queue and socket operations are removed. Upstream
code and all dependency licenses remain under the previous provenance records.
The new first-party adapters add no external runtime or binary dependency.
