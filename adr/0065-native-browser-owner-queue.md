# ADR 0065: bounded native browser owner queue

Status: implemented as an isolated runtime; concrete native backend and image
activation remain parent integration work. No booted Ladybird claim.

## Contract and API

`personality/browser-runtime` follows libc/runtime's immortal Activation and
unsafe NativeServices pattern, without libc exports, heap allocation, sockets,
protocols or architecture-specific configuration. `Runtime<B, N>::new(&'static B)`
requires the authentic owner context. Publish an immortal runtime exactly once
with `Activation<B, N>::install`. `export_browser_runtime!(SLOT, Backend, N,
early_fatal)` in one dedicated parent module exports the six queue/owner functions
from `personality/libc/browser/include/aluminos/browser-v1.h` plus the proposed
owner quit query. The macro's static SLOT is the activation handle. The query is
`uint32_t aluminos_browser_v1_quit_requested(void)` (0 or 1),
backed by `Runtime::quit_requested(&self) -> bool`. No request/network/present exports
are provided or stubbed. BrowserTask is the C repr capture/run/destroy triple;
nullable function-pointer representation permits explicit rejection of missing
callbacks. Null captures are allowed if the callbacks support them.

Required NativeServices methods: `mask`, `is_current_context`,
`is_owner_thread`, `now_ms`, `poll`, `wait`, `notify`, `fatal`.
There is no ordinary-quit owner exit hook.
`wait(&AtomicU64, observed, Option<absolute_ms>)` must implement an atomic
compare-before-park handshake with notify and a real deadline; it may yield
cooperatively. Poll must service native event sources. No default context,
dummy wait, or simulated native backend is included. Host test implementations
use actual thread identity, a mutex, condition variable and monotonic Instant.
The production implementation must enforce this image's sole-CPU cooperative
scheduler and reject interrupt/foreign execution. Mask restores prior IRQ state
and excludes scheduling/allocator mutation for the short state operation only.
The queue itself does not allocate. Backend hooks must not unwind.

## Ownership and bounds

The safe generic Queue owns typed values and returns rejected values intact.
Only the runtime privately adopts foreign captures, after the unsafe caller
transfers exclusive ownership. A producer never calls run or destroy. Enqueue,
enqueue_after and cancel never invoke foreign code inline. Cancellation marks a
token consumed and keeps its capture queued for destruction by owner dispatch;
repeated/unknown/zero cancellation is harmless. Dispatch removes the capture
before run, then destroys once. Destroy can enqueue, cancel and nest dispatch;
no core borrow, mask or lock spans either callback, poll or wait.

N bounds all outstanding captures, including active nested callbacks and those
currently being destroyed. Cancellation does not release capacity until destroy
returns. Tokens monotonically increase from 1, consume IDs for immediate tasks
as well, and never wrap/reuse. Timestamp overflow, exhausted tokens/capacity,
invalid callbacks/context, activation misuse and epoch wrap are terminal fatal
errors. The void ownership-transfer ABI cannot report rejection: fatal must
terminate, not unwind or recover while silently abandoning a capture. Rejected
captures are never destroyed on a producer. This is fail-closed termination,
not a successful enqueue or a graceful recovery guarantee.

Eligible tasks are dispatched in insertion order; future timers do not block
ready work. Cancelled captures are immediately eligible for retirement. No
mutable state survives scheduler waits or callbacks. Activation cannot reset or
unload; the foreign code, backend, and runtime remain mapped for image lifetime.

## Quit and nested loops (B1 correction)

### Browser foreign-task admission correction (2026-10-31)

The original fixed policy remains available for allocation-free low-level
consumers and its negative contract tests. Actual BrowserOwner construction now
selects `with_memory_backed_foreign_capacity`: `N` is inline metadata capacity,
not a browser timer/task ceiling. Additional foreign slots use fallible Vec
storage with the same monotonic token namespace and oldest-eligible ordering.
Cancelled, active and destructing captures remain owned until destroy returns;
enqueue/cancel still never invoke foreign code inline. Exhausted token/clock
arithmetic and actual metadata allocation failure remain terminal for the void
transfer ABI. The try API returns its exact capture without callbacks/publication.

Native completions retain their existing separately authorized capacity: their
inline partition is unavailable to foreign tasks, and their quota includes
active/destructing captures. Native admission never allocates. Runtime metadata
allocation occurs under its mutex and the producer's local IRQ mask, taking only
the innermost allocator lock. The allocator cannot enter Runtime/Host, schedule,
invoke foreign callbacks or unwind; no caller enters while holding that heap
lock. The retained BrowserOwner heap satisfies this order. Run/destroy, poll,
wait and all observations remain outside runtime metadata guards.

The actual executor tests reproduce the former capacity termination using the
unchanged fixed constructor, then exercise 1,025 live and 1,025 cancelled timers
through the browser policy. They also cover cross-thread Send transfers,
run/destructor reentry, native reservation retention and injected failure of the
real metadata allocator with exact ownership return/retry.

Ordinary quit returns to the existing C++ lifecycle. request_quit sets an
irreversible component quit flag, wakes the owner, and returns without running or
destroying any callback. dispatch_one returns on quit. At the outermost safe
boundary, with no active callback/destructor, it drains queued captures without
running them and returns to its caller. A nested dispatch after quit also returns,
but does not retire captures underneath active callbacks. Destructor reentry
cannot recursively drain: a depth guard defers it until the destructor returns.
No native exit hook, unwind or stack abandonment is involved in ordinary quit.

Caller-owned view close, GC roots, VM, producer and thread cleanup must execute
after the loop returns. Post-quit enqueue still accepts owned captures within the
bound, never runs/destroys inline, and wakes the owner; the caller must stop/join
producers and perform a final owner dispatch before releasing capture dependencies.
The queue cannot promise no later captures while producers are still live. Quit
is permanent, so restarting this component requires a separate future lifecycle
contract, not resetting the activation or queue.

The C++ consumer must be revised in coordination with the parent. This task saves
ONLY `personality/browser-runtime/evidence/browser-quit-contract.patch` against
CoreLoop.cpp, EventLoop.cpp, and browser-v1.h; shared C++ files remain untouched.
Its base source hashes are retained alongside it. The patch adds the owner-only
0/1 query, makes CoreLoop exec/pump/was_exit_requested observe component quit, and
makes Web quit invoke `Core::EventLoop::current().quit(0)` before queue shutdown.
This preserves Core's real pending-job cancellation, local exit code and normal
exec return. Local CoreLoop::quit remains a local exit request plus wake; it does
not itself irreversibly shut down the whole component. The additional final drain
in exec handles quit requested before exec entered. Manual pump users also own
the final drain after stopping producers.

Upstream EventLoopPluginSerenity.cpp was read from the pinned Spark2 source:
ordinary Web quit calls Core quit; spin_until deliberately calls `::exit(0)` when
Core exit is requested, before evaluating the predicate. That nested special case
is not authority to terminate every ordinary quit. The proposed native spin_until
checks Core exit/component quit before evaluating its predicate, then uses an
explicit `VERIFY_NOT_REACHED()` unsupported terminal boundary. It does not return
as though a false predicate succeeded or spin on an empty stopped pump. This is
an explicit unsupported boundary, not an implementation of upstream exit(0), a
graceful unwind, or a cleanup guarantee. If hit with a suspended callback, terminal
failure can abandon that stack; this is limited to the named nested-spin special
case. Supporting orderly component termination there requires a separate parent
lifecycle design. The Rust ordinary dispatcher itself remains returning even
when called recursively after quit.

The returning runtime and old C++ loops must not be wired together. The subsequent
browser-entry task applied the coordinated query/loop changes and rebuilt the
two affected objects in the pinned browser-quit layer. The combined source review
`audits/2026-10-27-browser-quit-source-r2.md` closes B1 at source/contract level;
actual browser lifecycle execution remains pending.

## Verification

`verify-spark3.py` runs only on Spark3: deliberately broken cancellation,
deadline, ordinary-quit return behavior, and shutdown retirement fail before the
unmodified host suite runs, then an x86_64
freestanding no_std library is compiled with at most eight jobs. Evidence is
retained under browser-runtime/evidence, including commands and source hashes.
No local builds/tests, ARM target, VM, kernel edits, or existing manifest edits
are involved. Host tests exercise owned producer transfer, actual blocking wake,
delays, nested dispatch/cancellation, token exhaustion, bounded rejection,
context/owner checks, one-shot activation, caller RAII after ordinary quit,
nested quit returning
through active callbacks, destructor reentry during shutdown and final retirement
after a late producer. C++ proposal compilation remains parent work. This does not
substitute for the parent's actual native hooks or Ladybird integration tests.
