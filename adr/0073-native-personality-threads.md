# ADR 0073 — owned native mlibc thread construction

Status: implemented source and compile boundary; final image integration and
actual pthread guest execution remain parent acceptance work.

The pinned mlibc `threads.cpp` calls AllocateTcb, PrepareStack, Clone in order.
Its `thread_join` observes `didExit` and reads the TCB after completion; it does
not free the TCB. The existing `aluminos_libc_thread_enter_v1` helper validates
TcbSet, invokes the upstream thread function, and reaches `mlibc::thread_exit`.
That path runs C++ TLS destructors, cleanup handlers, pthread key destructors,
publishes the return value/didExit and calls existing ThreadExit. We retain this
upstream path unchanged, including the existing runtime/backend ThreadExit.

## Construction and publication

A separate no_std `aluminos-libc-thread-runtime` owns the six pinned C exports
and errno translation. Its typed NativeServices boundary is implemented by
`kernel/src/personality_threads.rs`; no POSIX scheduler API is introduced.
AllocateTcb reserves a real affine PreparedThread from the real Scheduler,
allocates a guarded 1 MiB stack from authentic Frames + Host::map_owned, then
constructs the actual mlibc TCB with that ID and secure entropy through Owner.
Owner copies the sole final ELF PT_TLS image into separately owned storage,
zeroes tbss, and invokes the pinned upstream C++ TCB constructor. The final
metadata, descriptor and initialized bytes are authenticated parent inputs.

PrepareStack accepts a null raw stack and an explicit usable size of at least
1 MiB, rounded to pages. Zero selects 1 MiB. Guard requests of zero through one
page result in an actual one-page guard at each end; larger guards are honestly
unsupported by this adapter. The real owned mapping maximum is enforced. For a
different explicit size we allocate a new guarded owner before rebinding the
unstarted TCB and dropping the original stack. Supplied raw stacks are rejected:
a numeric address is not an owned mapping capability. Outputs change only after
successful preparation. The returned stack value is the actual top, checked
against the recorded TCB/stack pair by Clone; no user-created numeric value can
establish an ownership record.

Clone consumes the PreparedThread and stack into spawn_prepared with
Task::foreign, a retained TLS view, and the real helper trampoline. It registers
the actual task with personality_backend using foreign=true and then calls the
authenticated parent Runtime TCB hook. Cooperative publication never dispatches
the child inline. Failure after scheduler publication is fail-stop: no false
rollback unregisters a still-ready task. TcbSet never installs an arbitrary FS;
it checks the hardware FS value, actual scheduler current_id, and retained
registry owner. The trampoline copies its three scalar values out of the
scheduler context; no mutable Rust context borrow, guard or owned local survives
the nonreturning upstream ThreadExit.

## Exit and finite ownership

The supervisor calls Backend::reap from outside the departed stack. Native
try_join proves the task exited and releases its owned stack mapping, returning
pages to Frames under the real mask. The Runtime TCB entry is removed before
personality_backend::unregister_joined_task. This native resource reap is not a
replacement for pthread_join: mlibc's join may run before or after it and still
reads the same retained TCB.

The registry retains up to 64 child TLS owners, including failed/abandoned
construction, for the entire component lifetime. Joined slots are not recycled.
This is a finite quarantine, not claimed per-thread TLS reclamation. Exhaustion
at AllocateTcb is fatal under that ABI's infallible-or-fatal contract. Failed
preparation can leave its default stack owned until explicit shutdown. Only
unsafe reclaim_quiescent releases TLS and unstarted stacks after the parent
proves there are no CPU/saved contexts, live C pointers, joiners or destructors.
It rejects live native handles; the initial TLS owner remains parent-owned.

Exit delegates the status to a required parent terminate_component hook with no
mask or registry borrow held. The hook must implement actual component-wide
termination and never return. This is deliberately not ThreadExit of only the
caller and not a success stub. The parent must select a compatible initial
foreign entry/termination lifecycle; the old returning Task::new startup cannot
be abandoned through scheduler foreign exit.

## Parent wiring and stack admission

Add the isolated dependency and workspace exclusion; include personality_threads
only in the x86 test-cxx path. Construct and retain Backend with the same Host,
Frames, Scheduler, personality_backend and final TLS inputs used by cxx_guest.
Hooks supply actual current-context qualification, entropy, terminal Host-free fatal, authenticated
Runtime register_tcb/unregister_tcb, and component termination. Instantiate
export_threads!(THREAD_RUNTIME, personality_threads::Backend, early_fatal) once
and install the immortal backend before any C++ constructor may create threads.
Root/link the genuine aluminos_libc_thread_enter_v1 helper and its upstream
closure; rebuilding/altering C++ archives is outside this change.

Register the initial task via unsafe register_initial using its authentic
ThreadId and retained OwnedMapping/Owner references. current_stack returns only
the actual current registered task's usable base/size after FS+ID validation.
The VM admission callback can translate that report to its local stack report;
it must call this adapter rather than accept bounds from C. Reports confer no
mapping authority, cannot authorize guards, and never replace owned stack
registration. Parent periodically reaps native children and owns quiescence.

Tests use Spark3 only, at most eight jobs. They cover request policy, rejection
of forged raw-stack authority, rounding/overflow and usable-range admission.
A regression allowing supplied pointers fails assertions. The separate x86
fixture compiles actual Host, Frames, mapping ownership, TLS Owner, Scheduler,
backend and all six instantiated exports; it does not fabricate hardware or run
Linux threads. The compile fixture disables archive-discovery in its disposable
build script because it performs no final C++ link. Evidence is under
`tests/personality-threads/evidence`; it does not claim guest acceptance.


## Audit correction — mapping failure and executing-stack admission

The 2026-10-27 review identified two P1 failures in the original source. Host
map failure now reaches mapping_result's terminal fatal immediately, just like
unmap failure, before any outer IRQ-mask destructor can reenter poisoned Host.
The fatal contract forbids Host access, including diagnostics/context checks,
scheduling and unwinding. Frames allocation errors before mapping still return
honestly. This does not claim recovery from mapper poisoning.

Hooks.mapping_stack is a required `fn() -> Option<StackInfo>` authenticated by
the parent using current actual task identity/FS/retained ownership, or a
separately authenticated retained bootstrap dispatcher stack and identity. There
is no permissive default or arbitrary numeric registration. The adapter reads
hardware RSP and requires a non-overflowing owned usable range of at least 1 MiB,
with RSP inside it and at least 768 KiB below RSP available to mapping calls.
This conservative allowance exceeds the retained 197496-byte change_owned frame
and leaves room for nested inspectors/callers; it is a policy, not new measured
whole-call stack usage or hardware evidence. The parent may impose stricter
admission. Explicit child stack requests below 1 MiB fail before rounding.

Admission occurs before AllocateTcb, PrepareStack, spawn failure cleanup, reap
and quiescent cleanup, and again at the actual map and every OwnedStack drop.
Drop denial is terminal without first touching Host or consuming the mapping.
Map/unmap failure cannot return through any enclosing mask. A newly allocated
large destination never substitutes for authenticating the executing stack.

All record borrows end before mapping, unmapping, failure rollback, or native
try_join. A target record is temporarily removed and restored after its operation
without dispatch, so callbacks can read the current live task registry without
RefCell reentry. A construction target is unstarted and a reaped target is
exited; neither supplies the executing stack proof. A reap of a still-running
current task does not drop it. Quiescent cleanup similarly takes each record out
before dropping it. The parent retains its independent dispatcher proof for
supervisor calls; current_stack alone intentionally cannot authenticate it.

Focused Spark evidence is under tests/personality-threads/evidence/p1-fix. Tests
first rejected the old 16 KiB policy, then assertion mutations covered missing
minimum-owner size, missing remaining allowance and an incorrectly unwinding
mapping failure. The terminal-helper test uses a subprocess exit and an outer
cleanup marker; it tests the production helper's control flow, not fabricated
Host hardware. Seven tests pass, followed by the actual x86 adapter compile and
object/export check. No VM or guest/hardware claim is added.

## R2 correction — scheduler capacity rejection

The remaining capacity-path defect was in Scheduler::spawn_prepared: its locked
closure captured transferred owners by value and dropped them before the lock's
Core/Enter guards ended. OwnedStack admission legitimately reads current_id, so
full capacity caused scheduler reentry before reaching unmap. Prepared identity
never promised capacity.

The minimal scheduler correction stages stack/TLS/task in an outer Option. The
locked closure borrows that Option and takes owners only after finding a free
slot. On capacity rejection the closure owns nothing to dispose; owner cleanup
runs after Core/Enter release, under the unchanged caller allocation-mask
obligation. Success publication, IDs, capacity, return values and all APIs remain
unchanged. No alternate stack authority or admission bypass is introduced.

The focused regression first reproduced scheduler reentry from rejected-stack
Drop reading current_id. All ten scheduler model tests then passed, followed by
the actual x86 check/object exports. Evidence: tests/personality-threads/evidence/
r2-capacity. The production scheduler unsafe count remains 22; test count is 16.
No hardware dispatch or guest acceptance is claimed.
