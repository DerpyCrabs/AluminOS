# ADR 0034: bounded native cooperative threads

Status: x86 native smoke integrated in source and release-linked; parent guest acceptance pending.

The compositor requires independently schedulable owner/render threads. The
native interface owns tasks, stacks, TLS backing, join handles and condition
identities. There are no PIDs, descriptors, futex structs, traps, serialized
messages or process emulation. Personality performs all C/POSIX translation.

## Frozen interface

`aluminos_scheduler::Scheduler::new(host, capacity)` returns a pinned owner.
It is an unsafe, one-CPU foreground acquisition. Construction may run under a
short setup allocation mask. Dispatch/park must never enter with an outer Host
mask, from IRQ, from another CPU, or from a task's condition callback. It is
neither Send nor Sync. IDs are globally monotonic nonzero u64, never recycled
(including failed/retired owners); exhaustion is an error. Personality must
check its narrower C identity representation before publication.

`spawn(Box<dyn Stack>, Box<dyn Tls>, Task)` consumes three owners, returning a
noncloneable `JoinHandle`. Rejection releases all transferred ownership. Real
stack bounds come from an unsafe Stack implementor, not a public numeric stack
constructor. `thread_runtime::PageStack::allocate(&Frames, page_count)` retains
an authentic Pages lease. It exposes bounds but never a memory slice. Its bounds
are usable bytes; it does not invent guard pages. TLS implementors retain the
TCB/keys/DTV/static image until join. ARM accepts the actual TPIDR_EL1 value,
not the mlibc TCB address (the current pin needs TCB+128); x86 accepts FS base.
The architecture `install_thread_pointer` function supports initial TcbSet.

`Task::new` consumes a Rust FnOnce and must return `Exit`; its captures unwind
only to a fatal non-unwinding C boundary if they panic. No recovery is promised.
`Task::foreign` retains an owned context in the slot while calling its typed
nonreturning entry through a typed raw context pointer. No Rust context borrow
may survive foreign exit. Its unsafe `Thread::exit` path requires foreign stack/TLS
cleanup first and must never be called by Task::new. The retained context is
not moved onto the abandoned stack, so join destroys it exactly once. No C++
exception or Rust unwind may cross thread entry. Caller-owned C stacks need an
appropriate retained owner/lease, not PageStack ownership over borrowed memory.

`run(budget)` executes at most that many dispatches. A runnable thread must
cooperate by `yield_now`, `wait`, `join`, returning, or foreign exit. A CPU-bound
callback can monopolize the CPU: this is explicitly not preemption or SMP.
Idle reports the next absolute nanosecond deadline, allowing the parent to
service real events/clock and dispatch again. It does not fabricate clock ticks
or spin until time passes. The budget does not bound callback execution time.

`Thread::wait(&WaitToken, deadline, &mut unchanged)` rechecks the condition under
scheduler ownership with IRQs masked, publishes Waiting, and switches before
releasing the mask. False returns Changed (even if the deadline has elapsed).
`wake(token, all)` uses the same ownership. Wake and expiry take a waiter out of
Waiting only once. A wake before registration is intentionally not latched: the
personality must update its shared condition before wake, then recheck that
condition on wait, using upstream acquire/release atomics. The callback must
not reenter, allocate through foreign code, panic or yield. No SMP ordering
claim follows from local IRQ masking.

`Thread::join(&mut handle)` atomically parks a current thread until exit;
`try_join` also works from the dispatcher and returns None while live. Exit
wakes native join waiters after switching off the old stack. Join removes the
zombie, then drops retained task context, stack and TLS outside the scheduler
borrow, under a fresh short Host mask for bootstrap heap exclusion. A second join fails. Zombies occupy capacity until joined. There
is no detach/cancel: retain handles and drain/join all started threads before
dropping the scheduler; unstarted tasks can be dropped with the owner.

## Mechanism and ABI

The dispatcher and each task have independent ABI contexts. No mutable Core or
Slot borrow spans a switch. Slots and the scheduler have stable allocations.
The outgoing side transfers its sole outer IRQ token to the destination, which
restores it immediately. Parked stacks never retain Host tokens. Short nested
masks used for state access are consumed before switching, preserving the
permanent Host's global LIFO contract. IRQ handlers stay counter-only; they do
not call this scheduler. Foreground wake/service calls occur after IRQ return.

x86 SysV saves rsp, rbx, rbp, r12-r15, x87 control word, MXCSR and FS base via
RDMSR/WRMSR. No FSGSBASE dependency is introduced. New entries have the SysV
stack alignment and call frame. Red zone must be disabled in privileged code.
ARM base AAPCS64 saves x19-x30, SP, d8-d15 (the ABI-preserved lower 64 bits),
FPCR, FPSR and TPIDR_EL1. SP remains 16-byte aligned. SVE/SME PCS, Windows ABI,
shadow-call-stack x18, interrupt contexts and foreign unwind recovery are not
supported. Caller-saved SIMD/vector data need not survive an ordinary ABI call.
FP/SIMD hardware must be enabled before dispatch. Existing ARM entry enables
CPACR_EL1; existing x86 unwind initialization enables the necessary baseline
FP/SSE control access, but parent must place it before the first switch.

## Parent integration hooks and remaining gates

Parent owns workspace/dependency/export/main/feature/policy integration.
The `test-threads` feature enables the optional scheduler dependency, runtime
adapter and smoke module, and uses the real permanent Host and Frames. The scheduler build script generates the selected context module, matching
the kernel platform selection pattern (no architecture cfg in generic code): do **not** compile a second copy via arch mod,
or its global assembly symbols would be duplicated. Update unsafe/layer policy
only after reviewing these new boundaries; this task does not modify policy.

ClockIrq uses `BootstrapHost`'s existing Host trait methods: now_ns,
disable_interrupts and restore_interrupts. It does not borrow/mutate private
Runtime. Existing ACPI Host thread_id remains its bootstrap identity and is not
a native scheduler ID; personality must use Scheduler::current_id. Do not run
thread-switching components inside an existing mutable Host callback/borrow.

There is no `component_unwind` file in the inspected checkout. The actual
`component_runtime.rs` boundary has global BOUNDARY/PANICKING/FATAL state and
is not thread-local. Do not schedule under its active catch_owned scope. The production
`native_threads_allowed()` query reads all three globals; `ClockIrq::disable`
checks it before every scheduler mask and fails closed through the existing
fatal path. Smoke also rejects entry before allocating if the query is false. The
initial scheduler contract is fatal/no-unwind. Recoverable thread panics require
parent-owned thread-aware panic state and catch boundaries, not a mock catch.

Frames currently supplies permanently mapped writable pages without unmapped
guards. Parent needs real guarded Stack backing before promising guarded
mlibc stacks. It must supply real per-thread TLS construction/destruction and
secure canaries, install initial TLS, run C++ destructors before foreign exit,
retain thread handles through native join, and connect idle deadlines to the
existing event/clock loop. TLS switching restores the dispatcher's original TP.
These are concrete integration gates, not claims of working mlibc execution.

## Bounded native x86 guest entry

`unsafe thread_smoke::run(&BootstrapHost, &Frames) -> Result<Evidence, Error>`
is called outside Host callbacks, outer masks and catch_owned, after x87/SSE
initialization. It allocates two authentic 64 KiB PageStacks and two separate
Pages-backed ProbeTls owners. ProbeTls is only a native initialized word at FS;
it is **not** an upstream TCB, PT_TLS image, keys/DTV, canary, personality TLS or
thread-local panic state. Every switch must leave counter-only IRQ handlers
independent of that probe TLS.

A yields, B yields, A compare-and-parks, B publishes the condition and wakes A,
then B joins/parks on A. A resumes/exits, B resumes after reclaiming A, then the
dispatcher joins B. Eight dispatches are the fixed upper bound; the expected
path uses six and reaches Idle. Unexpected liveness failures use the existing
fatal sink rather than free live stacks or return their borrowed task data.
The evidence checks distinct scheduler IDs, six real FS base/FS:0 reads, six
FP-control observations, dispatcher FS/FP restoration, and four retained owner
drops after join. The fixed counters describe this exact asserted path, not
instrumentation suitable for arbitrary component workloads.

All setup expressions, including Task::new and its closure Box, execute under
a short real Host mask, which is explicitly released before dispatch. New
scheduler allocation is also masked internally. Task retains its closure Box
until join instead of allowing Box<dyn FnOnce> invocation to free it on an
IRQ-enabled task stack. Only its separately allocated closure is borrowed during
the call; Core/Slot/Task borrows do not span switches. Caller closure captures
still execute/drop on the task stack and must honor the heap contract; smoke
captures only references/scalars. Join destroys owners under a fresh mask after
removing the slot and releasing Core. Owner destructors must not yield, switch,
reenter the scheduler or invoke arbitrary foreign code. Final scheduler Vec/Box
destruction is masked by the smoke caller. General component allocation remains
a parent integration obligation, not blanket IRQ-safe heap permission.

The smoke's stacks have **no guard pages**, by explicit bounded-smoke approval.
Frames retains RW/NX mapping authority and owns each lease. No new mapping,
protection token or raw address constructor was invented. Browser/personality
PrepareStack still requires real guarded backing using admitted additive mapping
and retained Frames ownership; existing permanent HHDM leases alone do not
provide that guarantee. Thread-aware unwind recovery, mlibc TLS/TCB setup,
secure canaries and foreign destructors remain separate gates.

## Source gates and unsafe ceilings

Parent must register the scheduler layer and its build script as host tooling;
the build script selects the existing platform file by target and rejects
unsupported targets. Hosted state tests select `model_context.rs`, whose switch
always panics. It is not an executable scheduler backend. ARM sources were not
edited or compiled in this integration tranche. The x86-only context test file
retains the existing x86 layout checks and adds a native-x86 initial-frame test.
On Spark, only the layout check runs; privileged assembly is never executed.

Exact unsafe-keyword counts using `scripts/arch-check.py::code_only`, including
signatures, impls, blocks and tests (not comments/strings):

| Owned file | Ceiling |
| --- | ---: |
| kernel/scheduler/build.rs | 0 |
| kernel/scheduler/src/lib.rs | 22 |
| kernel/scheduler/src/model_context.rs | 2 |
| kernel/scheduler/src/tests.rs | 12 |
| kernel/src/thread_runtime.rs | 3 |
| kernel/src/thread_smoke.rs | 9 |
| arch/x86_64/context.rs | 13 |
| tests/architecture/src/context_tests.rs | 1 |

Parent owns policy approval/update. The adapter adds no panic authority and no
permission bypass. `source_gates.py` checks actual main/feature wiring, the real
three-global query, its use before the Host mask, backend selection, and setup
mask release before dispatch. These are source checks, not runtime proof.

## Evidence

Current checks run only on Spark3 (`spark-acb5`) in
`~/Projects/AluminOS-scheduler-0034`, at most eight jobs; no local builds/tests,
VMs, commits or agents. `verify-x86.py` performs focused source/model/layout and
actual x86 production-main release linking with `--features test-threads`.
The kernel ELF retains both context assembly symbols and has no undefined
symbols. The remote Cargo.lock delta is the kernel scheduler dependency plus
the scheduler package; parent owns applying/regenerating it.

`evidence/x86-*` records gate-deletion and deadline-boundary red failures,
restored seven-test model success, x86-only host layout success and actual x86
release link. A subsequent focused join-mask regression removes the mask to
prove destructor rejection, then passes with production code; eight model tests
now exist. These red runs are sensitivity checks, not claims of privileged
execution. The initial-frame test is source-present but not executed on Spark's
ARM host. Historical evidence from the original milestone includes both target
compilations; it is not a new ARM run or current integration acceptance.

The parent must execute the guest and validate evidence before claiming runtime
success. No successful native browser/personality execution follows from these
compile/link and state-model checks.
