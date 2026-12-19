# Proposed one-CPU deadline/event idle handoff

Status: the opt-in implementation and its limited verification checkpoint are
recorded in [IDLE-IMPLEMENTATION.md](IDLE-IMPLEMENTATION.md). The design and full
acceptance gates below remain authoritative; default policy is still legacy.
The [counter checkpoint](IDLE-DIAGNOSTIC.md) establishes active nonSMP busy idle,
not a timer/render cost ranking or successful scheduler/host parking. Existing
03/02 artifacts remain historical evidence, not controls for an eventual new
source/frontend build. No VM is started or fixture reserved for this design;
the parent review runner/fixture ownership is respected.

Implementation checkpoint: the local scheduler now exposes `idle_readiness()`.
It rescans every configured Slot without consuming wake outcomes or expiring
waiters, rejects task/reentrant/shared-domain callers, and returns Runnable for
ready or already-due work. The final sleep decision still requires the external
source and timer protocol below; the query alone is not a WFI permit. Spark1's
17 scheduler regressions pass, including a last-slot earlier deadline and a
foreground wake after cached Idle. Reproduce with `cargo +nightly-2026-10-26 test
--manifest-path kernel/scheduler/Cargo.toml`. Raw checkpoint output is retained
in `/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/scheduler01.log`.

## Actual path and resources

The closed1CPU8GiB BrowserDesktopMedia case uses `Scheduler::new`, local Slots
and the original bootstrap dispatcher. It has no shared WaitDomain, AP or SMP
service worker. `ExecutorWake` uses the local scheduler's authentic wait token.
The executor snapshots its epoch before polling, then takes a runnable/due/
cancelled capture or invokes owner wait. Local `Thread::wait` compares the
predicate, registers Waiting and switches under the real transferred IRQ mask;
local wake marks matching Slots Ready. Preserve that protocol.

`Scheduler::run(1)` returns Idle before `host.dispatch()` drains SCI/deferred
work. That work can publish runnable jobs. Its old Idle result therefore cannot
authorize sleep. The current nonSMP fallback calls `stall_us(50)`; Host delay
polls the native counter with `spin_loop`. Both `stall_us` and `sleep_ms` are
busy delay APIs, so substituting the latter is not the proposed fix.

ARM Runtime already retains the discovered GICv3 controller, GTDT physical EL1
timer binding and GenericTimer. The actual02 serial records timer counts1/2
and subsequent Runtime counts3/4 at1GHz; the smoke paths cancel/mask the compare
before normal Host use. Host later enables local IRQs. No periodic timer can
be assumed to wake a bare WFI. `Runtime::arm_timer/cancel_timer` are available
without SMP; the convenience Host idle wrappers are currently native-smp-gated.
Use the original Runtime owner rather than constructing another timer/controller
or enabling SMP to reach its existing5ms spin/WFI policy.

Relevant inspected sources:

- [dispatcher and admission](../../kernel/src/browser_guest.rs),
  [local scheduler](../../kernel/scheduler/src/lib.rs),
  [ExecutorWake](../../kernel/src/executor_wake.rs),
  [native executor](../../services/executor/src/lib.rs).
- [Host State/SCI/work/timer ownership](../../kernel/src/acpi_host.rs),
  [Runtime admission/programming](../../arch/aarch64/runtime.rs),
  [timer](../../arch/aarch64/time.rs), [counter-only IRQ entry](../../arch/aarch64/interrupt.rs).
- [IRQ preparation](../../arch/aarch64/irq_boot.rs),
  [native Runtime smoke](../../kernel/src/runtime_smoke.rs).
- [owner wait cap](../../kernel/src/browser_owner.rs),
  [libc sleep](../../personality/libc/runtime/src/browser.rs),
  [native compare_park](../../kernel/src/personality_backend.rs),
  [PCM worker](../../toolchains/cxx/current/services/NativePlaybackStream.cpp).

The audio worker's existing1ms sleep reaches `compare_park` and this same
scheduler as a finite native-thread deadline. The owner retains its10ms
noninterrupt input/network poll cap. A new handoff must preserve the earliest
deadline across **all** native threads, including pthread sleep/futex/join
waiters; it must not use only the engine's next Core timer or a new GUI refresh
interval. IRQ handlers still only count/quiesce/mask/EOI, never run callbacks,
wake Slots, acquire component state or advance DMA ownership.

## Proposed typed interface

Names/signatures below describe a proposed private Rust API, not existing code:

```text
// Scheduler-only construction, bound to this home/dispatcher; !Clone/!Send.
enum IdleQuery<'s> { Runnable, Quiescent(IdleTicket<'s>) }
fn Scheduler::idle_candidate(&self) -> Result<IdleQuery<'_>, Error>;
fn Scheduler::recheck_idle(&self, ticket: &IdleTicket<'_>)
    -> Result<IdleReadiness, Error>;

// Owned observations/leases; no State/Core/device/Console guard escapes.
fn BootstrapHost::observe_idle_events(&self) -> Result<HostEventReceipt, Error>;
fn BootstrapHost::arm_primary_idle(&self, events: &HostEventReceipt,
    deadline: AbsoluteDeadlineNs) -> Result<ArmedIdle, Error>;
fn arch::idle_wait_once(armed: ArmedIdle)
    -> Result<IdleReturned, (Error, ArmedIdle)>;
fn BootstrapHost::finish_primary_idle(&self, lease: IdleTimerLease)
    -> Result<TimerDrainObservation, Error>;

// The sole composition entry; internally enforces the complete ordering.
fn NativePrimaryIdle::try_once(&self, ticket: IdleTicket<'_>,
    events: HostEventReceipt) -> Result<IdleOutcome, Error>;
```

`IdleTicket` retains only immutable lifetime/identity information and copied
deadline metadata. A fresh bounded rescan of all64 Slots is authoritative;
Ready or already-due Waiting means retry dispatch. It requires the actual home
dispatcher (`Core.current` absent), no running/reentrant scheduler operation,
and the same scheduler identity. It does not borrow Slot payloads or call
`run`, `expire`, join, callbacks or destructors. No new queue epoch is needed
for the initial same-CPU design: no other native thread can execute between the
final masked scan and WFI, and IRQ entry cannot mutate Slots. Cross-CPU
publication would require separate reviewed arbitration and is not admitted.

`HostEventReceipt` copies the SCI binding observation, registration state and
existing monotonic `irq_id`, plus the timer observation. Capture it **before**
foreground SCI/work drain. Final validation checks the original receipts,
current registration identity, no pending WorkQueue item, healthy foreground,
and zero irq_depth/work_depth. Do not refresh away an IRQ arriving after drain.
The receipt confers no routing/configuration or callback authority.

`ArmedIdle` contains an owned one-attempt WFI permit and an opaque timer lease
generation, issued only by the existing Host/Runtime timer owner. It contains
no `&mut Runtime`, Host admission guard, controller borrow or device descriptor.
A checked nonwrapping generation/single-active-lease check prevents finishing
an old receipt from cancelling a newer compare. All receipt drops are inert;
normal control flow explicitly finishes exactly once. A failure retains
resources and cannot invoke cleanup from a destructor after terminal/poison.

## Handoff ordering

1. Preserve `run(1)` and the **immediate terminal guard**. No diagnostic clock,
   Host access, idle receipt construction or cleanup precedes that guard.
2. Outside Console/State/device borrows, observe Host sources; execute normal
   `host.dispatch()`. No SCI/work callback is moved under the idle mask.
3. The old Idle result may trigger an attempt, but never authorizes it. Query
   the scheduler again after drain. Runnable/due work returns to dispatch.
   Obtain the fresh earliest deadline including every registered native waiter.
4. Admit only the closed nonSMP one-CPU foreground dispatcher, healthy Host,
   original IRQ vectors/roots/EL1 stack mode and installed exception stack,
   stable counter frequency/epoch, no live Console owner and zero incoming
   Host mask depth. Architecture admission must also verify that IRQs were
   enabled on entry and the GIC CPU interface/priority still admits the timer;
   depth zero alone does not prove either fact.
5. Acquire **one owned affine idle IRQ token**. Recheck scheduler readiness and
   original Host source receipts. Bounded nested metadata masks may be used for
   the scans but end before proceeding. No scheduler/Host callbacks, allocation,
   logging, yield or foreign code run inside this transition.
6. Compute/validate the real absolute earliest deadline. The existing10ms owner
   fallback is already represented by its registered wait; do not add a second
   periodic tick, extend it, round a short timer to1ms or adopt the SMP5ms spin
   policy. First candidate declines an unbounded/no-poll-deadline situation
   rather than sleeping indefinitely or inventing a poll bound. Such a decline
   makes this closed-profile qualification incomplete; it cannot hide as a
   successful optimization. Other profiles remain on their explicit old policy.
7. In a **short** Host transaction, validate/arm the original Runtime compare
   and unmask its retained PPI using existing checked upward tick conversion.
   Release that transaction and every mutable State/Runtime reference. Never
   call the scheduler or `BootstrapHost::now_ns` from inside `Host::with`.
8. Recheck the native time/deadline and scheduler/source predicates after arm.
   Expired or changed means skip WFI and finish the owned attempt. Otherwise
   consume the architecture permit with DSB/WFI under the owned local IRQ mask.
   Only immutable retained owners, owned scalar receipts and that deliberate
   idle token span WFI; **no Console/Core/Host State/queue/device/borrow guard**
   spans it. Keep the GIC priority/Group1 and timer binding enabled for wake.
9. A WFI return may be early/spurious. Restore the exact idle token **before**
   foreground timer cleanup, with no State/guard live, so the existing bounded
   pending IRQ entry can execute. It clears an expired timer condition before
   EOI and preserves a future compare when a stale timer IRQ is delivered
   (`ISTATUS` check). Record observed counters/time, not an invented unique cause.
10. Finish the matching timer lease using its own short affine cleanup mask and
    Host transaction: cancel the old compare and mask its existing binding via
    Runtime. Release State and Host admission before restoring the cleanup
    mask. Already accepted pending delivery cannot
    be retracted; do not clear GIC pending state, reset counts or claim a stable
    count proves a drained route. The permanently retained binding/vector/stack
    still own late PPI delivery. A later arm unmasks the same binding; its old
    pending IRQ must not disable the new future compare. Cleanup therefore
    establishes compare cancellation plus retained late-delivery ownership,
    not proof that all pending hardware state disappeared. SCI remains the normal
    Host foreground drain, not an IRQ callback added by idle.
11. Outside those scopes, drain pending SCI/work in normal foreground before
    another idle attempt; then reenter the guarded scheduler loop and expire/run
    jobs using genuine time. A timer counter increment or WFI return alone never completes
    a wait, media period, render fence or foreign task. Retain normal GC,
    services, FIFO and adopted C++ key handling even during output suspension.

Post-arm skips also restore the idle token and finish their matching lease;
pre-arm skips own no timer lease. Hardware/admission/cleanup failure is not a
reason to continue with uncertain timer ownership: use existing fail-closed
retention/terminal rules, without unwinding or further Host calls after poison.
No timer, route, stack, pending DMA buffer or queued capture is reclaimed here.

Arm documents that a pending IRQ can wake WFI despite a PSTATE interrupt mask,
whereas a blocking GIC priority mask prevents that wake. This is why the final
recheck and WFI share the local mask, not a disabled GIC wake route.
[Arm critical-interrupt guidance, p7](https://documentation-service.arm.com/static/5ed6547eca06a95ce53f9321).
Compare programming, interrupt enable/mask and deassert-before-EOI remain the
existing physical timer model, not a new timebase.
[Arm Generic Timer v1.1, pp11–12](https://documentation-service.arm.com/static/633d612a4c59b30b51771183).
WFI can return without proving host descheduling; host CPU measurement remains
independent. KVM scheduling and cooperative foreign callbacks preclude a hard
real-time guarantee from this protocol alone.

## Required race/ownership regressions

| Window/control | Required result |
| --- | --- |
| Source publication races executor poll/Thread wait registration | Existing epoch comparison/Slot wake wins once; no new wait algorithm |
| Host callback wakes a thread after cached `run(1)` Idle | Fresh rescan rejects sleep; include worker/audio waiter, not just owner |
| IRQ delivered before drain or after drain/before idle mask | Original receipt invalidates sleep even if foreground `seen` was updated |
| IRQ asserts after final masked check/before WFI | Pending admitted signal wakes WFI; restore runs counter-only entry |
| Deadline becomes due during scan/programming | Skip sleep; no early callback, no invented later deadline |
| Earlier native pthread/audio deadline than engine timer | Earliest Slot deadline wins, including equality/ceil/overflow cases |
| Early/spurious return or old pending timer after rearm | No fabricated timeout/completion; future compare survives stale delivery |
| Cancel/finish twice, wrong scheduler/home/task/lease generation, active caller mask/Console/State | Reject before inappropriate park/MMIO; no token leak or cancellation of a newer arm |
| No finite admitted poll bound, missing timer/route, changed controls or program failure | Explicit unqualified/fail-closed result; no bare WFI or silent success fallback |
| Busy PCM, pending GPU/network DMA, closing/adopted native capture | Ownership/retirement unchanged; no queue consumption, free/reset or manufactured completion to permit idle |

Use existing scheduler/executor/WorkQueue/mask-token fixtures as contract tests.
Mutation controls must demonstrate failure when freshness, pre-drain receipt,
all-thread minimum, rounding, cleanup generation or terminal ordering is removed.
Model interleavings are not genuine IRQ/DMA corruption evidence. A separate
bounded ARM/KVM1CPU≤512MiB native probe must exercise the actual Runtime timer,
masked pending wake, cancel/rearm/stale IRQ and post-return drain. No browser
constructor is attempted in that small profile. During a timer-wake trial,
send no QMP query/input/screendump to rescue progress; a host watchdog may stop
a failed VM, but that exit is not a successful wake. Preserve all failed output.

## Matched qualification proposal — thresholds require review before coding

Use one exact reviewed source snapshot containing both explicit legacy and
deadline policies. Default stays legacy initially. Build selection changes only
the owned policy switch; freeze identical compiler, kernel source manifest,
original browser/dependency pins, frontend/assets, media bytes, backend/config,
firmware template, QEMU/slirp, CPU affinity and feature/observer settings within
each comparison. No new source, service restart or frontend update between
controls and candidate. Existing per-run clock/TLS/nonce/output policies are
unchanged and individually recorded; pristine VARS starts from the same pinned
template, never a previously written image. Original02 is context, not this
new source's control.

The following predeclared finite gates are proposed, not measured results:

| Gate | Bounded method and proposed pass criterion |
| --- | --- |
| Native timer/event wake | ≤90s1CPU probe;1000 callbacks per0/50µs/200µs/1ms/5ms/10ms/16ms class. Zero early/missing/duplicate callbacks. Native p99 deadline→callback lateness ≤max(1ms,worse legacy-control p99+0.5ms), empirical max≤20ms. Also report arm→IRQ/WFI-return observations separately; no percentile addition or host/guest subtraction. |
| Idle CPU | Outer policy order Legacy1/Deadline/Legacy2; each same1CPU8GiB combined VM runs existing20s one/two/one usable-app-window phases after8s settle, retaining primary browser and shell. No timed screendump/QMP/pause/input. Raw proc/QMP PID binding and exact-tail visual proof remain. Proposed material reduction: process **and** vCPU CPU at least50% below both matching legacy controls in every state; failed functional/latency gates override a CPU gain. |
| Real input latency | Reuse the existing explicit ARM BrowserGpu input-latency fixture/collector unchanged, separately paired Legacy1/Deadline/Legacy2 with its own identical admitted pins/frontend. It is not enabled inside BrowserDesktopMedia.200 accepted key and200 wheel trials per policy, ≤180s collection. Proposed p99 host command→matched flush ≤min(50ms,worse control p99+5ms); any missing/reordered/rejected trial fails. Retain max/outliers and the existing causal marker/capture checks. |
| Combined app/media | Same literal backend four-file snapshot, real launcher/controls, fresh target body+overlay+Page proof, input while PCM advances, pause/resume/replay, full source extent/waveform and rendered Ended, cancel→audio retirement→FIFO/closed→fresh reopen. Current fixture-version-specific oracles remain strict. No new interior silent gap exceeding worse control by one10ms PCM period; retain full captures/WAV. Steady input-visible progress watchdog1s and mode/same-size-recovery3s, with source-derived geometry. |

These are empirical qualification budgets, not architectural worst-case bounds.
If a control itself fails a required gate, or the candidate regresses latency,
keep it unqualified; do not move thresholds, add a short-spin policy, weaken
waveform/retirement checks or select a better run after seeing the result.
Qualify current supported→small-mode suspension→same-supported recovery and
input/close behavior when that parent source is part of the frozen baseline.

The existing [input-to-flush harness](../input-latency/README.md) supplies both
latency endpoints from the same QEMU trace clock; it is a software presentation
proxy, not photons or exact browser-frame identity. The pinned8.2.2 log backend
uses gettimeofday; reject clock/order regressions. Guest receipt→paint/flush
intervals stay within guest time and are supplemental. CPU uses host monotonic
proc sampling. The combined profile's existing exclusion of input-latency
overrides is preserved; real app input/media proof is a separate gate from the
latency fixture, never inferred from monitor status or an unrelated flush.

Record SSE headers and established/closing TCP states, timeouts, GC, heap/live
window counts, host load/affinity and callback/wait/WFI observations in all runs.
Network/GC differences are retained confounds, not correction factors. Candidate
and controls need comparable delivered work/PCM; CPU cannot be lowered by
starving services or moving work into an unmeasured helper. No builds or other
owned VM overlap measurement, and only the assigned Spark1 resources/PIDs are
used. A WFI hint count or stalled virtual clock cannot substitute for lower
host CPU **and** preserved wake/input/media progress.

## Future edit boundary

An approved implementation would add the bounded scheduler query, a private
kernel primary-idle composition, narrow Host event/timer arm/finish methods,
and an ARM Runtime/architecture leaf using the retained resources. The browser
primary dispatcher supplies the guarded composition call. Any new architectural
assembly site needs an explicit ADR/unsafe-budget review; none is added here.
The existing SMP idle policy, owner poll/wait algorithms, refresh intervals,
ShellView/CoreLoop, driver DMA/IRQ setup, app/UI code and browser ABI/archives
are unchanged by this proposal. Parent mode/input/layout hunks stay reserved.
Selection/demo/wrapper scope must be coordinated separately, with explicit
one-CPU ARM admission and no default promotion before all gates pass.

## Parent implementation scope review

The parent inspected the active dispatcher, local scheduler, Host timer/SCI
ownership and Runtime compare/interrupt handling, and independently checked the
Arm references above. Implementation may now proceed in the proposed native
boundaries, with the legacy default preserved. Scan all configured Slots (64 in
this composition), not only the browser owner or a hardcoded prefix. Receipts,
timer generation and the final masked recheck must remain explicit; an inert
drop or cancelled compare never proves that pending delivery disappeared.

The race matrix and finite native, matched Legacy1/Deadline/Legacy2 CPU, separate
input-latency and combined media/input/retirement gates above are the predeclared
qualification criteria. Preserve the thresholds and failed results. Closed
selection must reject unsupported cases before provisioning; comparison inputs
may differ only by the recorded policy selector, not observer settings, engine,
frontend or services. No fallback, missing finite deadline or watchdog rescue may
be counted as successful parking. No code/default promotion follows from this
design review; each source checkpoint and actual qualification needs review.

Platform owns the new bounded scheduler query, short Host event/timer helpers,
architecture wait receipt, isolated composition and nonSMP dispatcher handoff.
Coordinate selector/fixture and budget/ADR additions. Shell input, mode recovery,
VM/pump lifetime, refresh policy, native Task ABI, frozen archives and driver
DMA/IRQ admission remain outside this implementation. A new assembly/unsafe
site needs its actual ownership contract and exact budget, not a blanket ceiling.
