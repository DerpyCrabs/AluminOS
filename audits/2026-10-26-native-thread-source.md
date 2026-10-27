# Native x86 thread source review — 2026-10-26

Disposition: **approved at source level for the first bounded x86 native-thread smoke; no consequential implementation blocker found.** This is not guest acceptance. The prior scheduler evidence was source/static/model evidence, and this review does not promote it to runtime evidence. The author-reported Spark3 release link and pending focused red/green logs were not independently rerun or authenticated here.

Only this audit was written. No builds, tests, VMs, agents, source edits or policy edits were performed. The only executed source analysis was unsafe-keyword counting with the existing `scripts/arch-check.py` `code_only` lexer (not the policy checker or test suite). Independent scene-clone changes and already accepted test-input behavior are outside scope.

## Reviewed safety and execution path

- **Assembly ABI:** `arch/x86_64/context.rs` matches its C-layout storage: rsp/rbx/rbp/r12–r15 at offsets 0–48, FS base at 56, MXCSR at 64, x87 control at 68; size 80, alignment 16. RDMSR/WRMSR use ECX=IA32_FS_BASE, split/recombine EDX:EAX correctly, and do not destroy the incoming RSI pointer. SysV callee-saved integer registers and FP controls are restored; caller-saved vector data is outside this cooperative call contract. A fresh saved rsp is top−8; `ret` enters the trampoline at aligned top, and `call r13` enters Rust with rsp modulo 16 equal to 8. The freestanding x86 target supplies the no-red-zone environment. This is neither an interrupt-context switch nor a Windows ABI implementation.
- **Ownership and borrows:** the pinned scheduler and separately boxed slots keep context addresses stable. `locked` returns raw context/start pointers after its Core/Slot/Task borrows and reentry guard end. No protected Core/Slot/Task borrow crosses `context::switch`. The closure allocation is separate: its active mutable call borrow ends before marking Exited. The one-shot FnMut wrapper retains its box until join, avoiding Box<dyn FnOnce> deallocation on the unmasked task stack. Smoke captures are references and a handle, without allocating destructors. Foreign entry retains its owner off-stack and requires raw-context borrow/local cleanup before unsafe exit; that path is not exercised by this smoke.
- **Allocation and reclamation:** setup's short HeapMask covers owner boxing, task boxing, scheduler creation and setup-error cleanup, then is explicitly dropped before run. Scheduler creation masks its allocations; successful joins remove zombies under the short Core borrow and destroy their boxes, stack and TLS under a fresh mask off the departed stack. Final scheduler/Vec destruction is separately masked. An unexpected live-task outcome terminates instead of returning and freeing borrowed live state. Four Counted owners represent two authentic stack leases and two authentic probe-TLS leases; successful completion follows their actual field destruction.
- **IRQ restoration:** each switching operation acquires one outer Host token, uses and consumes a nested token for short state access, transfers the outer token, then restores it immediately on destination arrival. The actual BootstrapHost adapter pops its affine mask stack in LIFO order and restores the saved architecture state. Its State borrow/busy guard ends before any switch. No parked stack retains a Host mask. Condition comparison, Waiting publication and the switch are covered by the same outer mask. IRQ handlers remain outside scheduler entry and component TLS use under the existing sole-CPU contract.
- **Panic gate and placement:** `ClockIrq::disable` checks all three actual globals, BOUNDARY/PANICKING/FATAL, before acquiring a scheduler mask. Main invokes the smoke after `catch_owned` has ended and after authentic Host creation, outside Host callbacks and mask guards. `PREPARE_COMPONENT_UNWIND` precedes it. Outside the global catch boundary, a task panic terminates rather than recovering across contexts. No thread-local panic recovery or personality TCB is claimed.
- **Backend and features:** scheduler build.rs selects the architecture file by exact freestanding target and the non-switching model for the native host. Generic scheduler code has no architecture cfg dispatch; model switching deliberately panics. `test-threads` selects the scheduler dependency and display image. Kernel build.rs rejects ARM, test-input combination and inherited incompatible failure/probe cases. The architecture test module inspects x86 layout without executing the privileged switch.

The approved stack exception is exactly **two unguarded 64 KiB owned-page stacks for this finite smoke**, plus dedicated initialized probe TLS. It does not authorize browser/personality threads on unguarded stacks. Guarded stacks, personality TLS/TCB construction, foreign destructors and recoverable per-thread panic state remain outside this approval.

## Actual smoke predicate and harness

Source tracing gives six dispatches within the budget of eight: A yields; B yields; A parks on the condition; B sets it, wakes A, then parks joining A; A verifies the resumed state and exits; B joins/reclaims A, verifies its own resumed state and exits. The dispatcher observes Idle and joins/reclaims B. Thus parks=2 includes one condition park and one join park, while wakes=1 counts the explicit condition wake (not the scheduler's internal join wake).

Each task checks its actual FS-base MSR, its distinct word through `fs:[0]`, and its distinct installed MXCSR/x87 controls three times. Success requires six TLS checks, six FP checks, progress=15, four reclaimed owners, dispatcher FS/FP restoration and restored dispatcher identity. The fixed event totals in Evidence follow the checked, deterministic path; they are not presented as general-purpose instrumentation.

`ImageCase::Threads` selects `test-threads` in an isolated build directory and the existing display/QMP runner. It retains checked scanout, acknowledged host quit, clean lifecycle, process success and timeout rejection. Before xtask returns success it additionally runs `scripts/test-threads.py` against serial.log. That predicate requires exactly:

```text
AluminOS: THREADS threads=2 yields=2 parks=2 wakes=1 joins=2 reclaimed=4 tls=6 fp=6 restored=true
```

It rejects missing/duplicate/wrong thread records, failure diagnostics and an incomplete final line, and requires the unique display-ready and TEST PASS lines in that order after the thread record. A fatal halt without serial completion cannot satisfy the combined harness. The parser fixtures were read, not run. Actual guest execution with this predicate remains required for runtime acceptance.

## Exact unsafe ceilings

The following exact counts are approved for the reviewed source, with no spare allowance:

| File | Ceiling |
| --- | ---: |
| kernel/scheduler/src/lib.rs | 22 |
| kernel/scheduler/src/model_context.rs | 2 |
| kernel/scheduler/src/tests.rs | 9 |
| kernel/scheduler/build.rs | 0 |
| arch/x86_64/context.rs | 13 |
| arch/aarch64/context.rs | 4 |
| kernel/src/thread_runtime.rs | 3 |
| kernel/src/thread_smoke.rs | 9 |
| tests/architecture/src/context_tests.rs | 1 |
| kernel/src/main.rs | 29 |
| kernel/src/component_runtime.rs | 2 |
| kernel/build.rs | 0 |
| xtask/src/main.rs | 0 |
| xtask/src/memory_probe.rs | 0 |

ARM context boundaries were read for source-budget approval only; no ARM guest approval follows. Main's additional unsafe site is the reviewed smoke call (28 → 29). At review time unsafe_budget.toml still held main=28 and lacked the new thread-file entries. The author must register these exact ceilings before claiming policy compliance; this audit does not claim the checker passed. Unrelated whole-project ceilings are not approved here.

## Reviewed source identity

SHA-256 values distinguish these reviewed bytes from concurrent changes:

```text
2eb9d2cac0d9a38c80b8747956383ec8c993ee481323224d5d41c30c8096e472  kernel/scheduler/src/lib.rs
eedf990b4183ca588183141b1bb0be8379d55ee1a193e162edf22e953af9c4d8  arch/x86_64/context.rs
e3743e611e63ab95a448b069a27e3fb6153063ac1e7c4771f994f8c9a6375630  kernel/src/thread_runtime.rs
c2b0341507f1a024c4be93291f9fc6c6414fbb6a6109b4194edf23d1133b1a47  kernel/src/thread_smoke.rs
b2c61e7af018c081f88e3359598facfe72dfa4bcedcbb5bd2c319cadc4eea106  kernel/src/component_runtime.rs
6dcdcd0f8c785030b78a04f128b9871a41923d88bbfadff4bd776cecb0d9680a  scripts/test-threads.py
```
