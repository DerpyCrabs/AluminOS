# Returning native quit adapter layer

This layer applies the reviewed queue owner's browser-quit-contract.patch to
CoreLoop.cpp, EventLoop.cpp and browser-v1.h, without changing its semantics.
The shared authoritative files live in personality/libc/browser. The normalized
native-quit.patch targets Libraries/AluminOSBrowser; sources.lock.json freezes
both original and revised bytes. No Rust runtime or native backend code changes.

## Contract reviewed against the pinned upstream

- Ordinary Web quit first invokes Core::EventLoop::current().quit(0). The pinned
  Core implementation cancels pending jobs before setting the local exit state.
  Web quit then requests irreversible component queue quit and returns.
- Core exec/pump/was_exit_requested observe local exit and component quit. Exec
  returns the local exit code; pre-existing component quit gets an owner dispatch
  for retirement before return. Local Core quit alone does not shut down the queue.
- dispatch_one returns after quit. Outermost safe dispatch retires captures
  without running them; nested dispatch does not destroy captures under active
  callbacks/destructors. Caller must stop/join producers and perform final owner
  retirement before releasing capture dependencies. No ordinary owner exit hook.
- Web spin_until checks Core/component quit before evaluating its goal. It fails
  via VERIFY_NOT_REACHED when interrupted. The pinned upstream also handles quit
  before the predicate, but exits the process there; the native port explicitly
  marks this nested case unsupported. It does not fake a satisfied predicate,
  spin forever on a stopped queue, or claim graceful unwind/cleanup.
- The bounded browser-entry pump also stops on the flag, returning its existing
  STATE code. No function signature or status number changes. Zero-count calls
  only inspect state; they do not retire captures.

The patch's closing-brace change was inspected in context: it correctly closes
both the expanded quit function and its namespace. No critical patch defect was
found. Current active callbacks retain their normal return path; this does not
promise preemption of a callback or batch already running when quit is requested.

Seven queue/owner imports: assert_owner_thread, enqueue, enqueue_after,
cancel_task, dispatch_one, request_quit, quit_requested, each prefixed
aluminos_browser_v1_. The C query is uint32_t, exactly 0/1. The remaining browser
imports are request_start, request_cancel, present. No network/present stubs.

## Rebuild and evidence

Spark2 only, x86 only, one job. Only CoreLoop.cpp.o and EventLoop.cpp.o were
compiled using their original commands plus function/data sections and an
isolated revised-header include path. The header change is additive; no layout
or existing signature changed. No other archive member needs recompilation.
Every old/new member was compared and exactly those two differ. Original
native-source and LibWebView archive remain byte-identical; only shared recipe
sources are revised. The scratch source overlay matches them exactly.

Both objects contain the query import and have no exit/_exit/quick_exit/
pthread_exit import. Numbered ordinary-return/nested-terminal semantics are
visible in the source patch and x86 disassembly. No execution test was run;
the queue owner's Spark3 runtime/source checks were not rerun.

New LibWebView SHA256:
`e53e29a6b97dea7e1a54d1480c7642a5c9a76d9fa153c1c3f23356e46a0676d1`.
Original LibWebView SHA256:
`1c4d88c4e3651bee626c3161c23b6746672a3ed8b101502de9e627c981bdcac6`.

```sh
rsync -a toolchains/cxx/browser-quit/ spark-2:Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/browser-quit/
# Also transfer the three revised personality/libc/browser files and browser-entry recipe.
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/toolchains/cxx/browser-quit/build.py'
ssh spark-2 'python3 ~/Projects/AluminOS-cxx-entry/recipe/personality/libc/browser-entry/build.py --variant quit'
```

build.py requires a fresh build/x86_64-browser-quit path; preserve an earlier
owned run before rebuilding. It checks inputs.lock.json, applies only an exact
known source state, and compares the result to the shared sources. The regular
browser-prepare.py now applies/verifies this layer after its adapter copy step;
that broad preparation/build was not run for this task. Existing native-bindings
CMake selection already includes both objects and needs no alteration.

The final browser link uses this LibWebView, native-memory LibCore and exact
fine-section libc/AK/ICU archives. All earlier archives/pins/evidence are kept.
Strict --no-undefined --gc-sections link is still red with **99 unresolved**:
10 browser imports, 88 libc service imports, executable-path. Relative to the
98-symbol native-memory closure, the **only** addition is quit_requested; no
symbol is removed. Complete pins and compressed retained maps are under
personality/libc/browser-entry/evidence/quit. Parent owns runtime/backend wiring,
shutdown integration and fresh review. No full-engine rebuild or VM was used.
