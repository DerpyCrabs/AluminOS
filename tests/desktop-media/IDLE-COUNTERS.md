# Proposed native idle counters — no implementation

The matched03 result is [idle saturation](IDLE.md), not a rendering cost ranking.
The following read-only trace identifies useful observation boundaries. None of
the proposed hooks, features or policy changes is implemented by this document.

## Active-profile correction after compile admission

The original inventory below included **available SMP code**, not a proof that
it was compiled into03. The closed BrowserDesktopMedia feature selects neither
`test-browser-smp` nor `native-smp`. Its active primary idle branch calls
`BootstrapHost::stall_us(50)`, which polls the native clock with `spin_loop`.
Its HTTP/TLS work is polled on the owner rather than the separate SMP worker.
Therefore the5ms SMP spin threshold/WFI counters and HTTP worker branches below
are **unavailable in this profile**. No SMP feature is added to make them visible.
Historical03 establishes idle saturation only; it attributes nothing to5ms/WFI.

The approved diagnostic must explicitly report architecture-idle availability
false, retain actual native wait outcomes without claiming parking, and count
real `LegacyStallCalls` and `LegacyStallNs` around the existing50µs call. Those
nanoseconds are an elapsed native wall observation, not exclusive host CPU.
This correction does not change any profile, clock, threshold or browser input.

## Existing path

1. `personality/libc/browser/CoreLoop.cpp`: Core wake publication coalesces on
   `core_wake_pending`. Processing clears that flag before callbacks. Core
   timers use native delayed captures and rearm after their callback; ordinary
   pending Core events can be processed without entering native dispatch.
2. `services/executor/src/lib.rs::dispatch_one`: snapshot epoch, poll native
   sources, take the oldest runnable/due/cancelled capture, or wait for the
   earliest queue deadline. One service poll is neither one executed callback
   nor one HTML task. Cancelled captures retire without executing their callback.
3. `BrowserOwner::wait_ns`: input `prepare_wait` can return ready before a
   scheduler wait; otherwise preserve the executor deadline or apply the10ms
   input-poll fallback when interrupts are unavailable.
4. `ExecutorWake::wait` returns `Changed`, `Woken` or `TimedOut` from the genuine
   home scheduler. The owner currently discards that value. Changed is the
   atomic predicate race, not a hardware wake. TimedOut alone does not distinguish
   an already-expired deadline from a parked timeout. Woken means a token wake,
   not a uniquely identified device IRQ.
5. `kernel/src/browser_guest.rs` runs at most one native thread per scheduler
   call. `RunResult::Budget` records a real switch; `Idle{next_deadline}` means
   no runnable thread at that observation, not proof of host sleep.
6. ARM `primary_idle` rechecks native epoch and IRQ observations. It returns
   immediately for changed observations or an expired deadline, spins when the
   deadline is within5ms, and otherwise uses WFI. Existing `spin_accounting`,
   `idle_counts` and `idle_accounting` expose entry/time/return/timer/SGI totals.
   These are guest wall-time observations, not host KVM CPU-time attribution.
7. The HTTP worker also shares CPU0 in the one-CPU profile. Its bounded drive
   can publish work, yield for pending/cancelled work, drain up to eight immediate
   polls, retry ready ingress, or wait for its own token/deadline. Counting only
   browser-owner callbacks would miss this thread's runnable work.

The inspected executor, wake, HTTP worker, CoreLoop and ARM idle files hash-match
the frozen966 source. Current `browser_guest.rs` differs from that snapshot only
in the shell-input initial URL selection; its primary dispatcher is unchanged.
No conclusion about which branch dominates03 can be drawn without counters.

## Bounded proposal for coordination

Use a separate explicit diagnostic compile-time gate for the existing combined
case. Ordinary backends keep default-false observers; no new task ABI, C++
object, browser archive, clock policy, timer interval or device behavior changes.
Do not enable the existing scored deadline-trace fixture. Mark every diagnostic
image and its overhead separately from the accepted uninstrumented03 image.

| Boundary | Scalars to retain | Meaning and limit |
| --- | --- | --- |
| Native owner poll | Calls and elapsed time; HTTP/input source publication counts | Service work, not HTML/render jobs |
| Executor selected entry | Immediate callback, native callback, due timer, cancelled retirement; callback time | Count only after real queue selection; cancelled timers never count as fired |
| Empty executor queue | Wait requests; requested deadline buckets: expired,≤1ms,≤5ms,≤10ms,>10ms,none | Genuine remaining time at observation; no invented timer activity |
| Owner wait adapter | Input-ready early return; actual `ExecutorWake::wait` entries/returns; elapsed time; Changed/Woken/TimedOut | Distinguish a call from successful parking; timeout subtype remains unresolved initially |
| Source/queue publication | HTTP source, input source, accepted enqueue/cancel notifications; actual awakened waiter count | Epoch publications are not interchangeable with hardware IRQ delivery |
| Primary native dispatcher | Budget and Idle returns, earliest-deadline buckets | Includes other native runnable threads; not an owner-only count |
| Existing ARM snapshots | Spin entries/time, WFI entries/returns/time, timer and SGI observations | Reuse existing counters; IRQ categories can overlap |
| HTTP worker, only if needed | Drive/published/blocked, ready/pending/immediate-yield branches, wait entries/results | Attribute a runnable network thread without changing its eight-poll policy |

Proposed shared hunks are additive observer definitions/calls in
`services/executor/src/lib.rs`; `NativeServices` poll/wait/notify implementations
in `kernel/src/browser_owner.rs`; and scalar observations around the existing
primary `scheduler.run(1)` in `kernel/src/browser_guest.rs`. Store/report bounded
atomic counters in a new isolated native diagnostic module. An explicit kernel
feature/xtask selection and its admission tests require parent coordination.
The optional HTTP pass touches only its drive/yield/wait observations and also
needs coordination. Shell confirmed these owner/dispatcher hunks do not overlap
its current activation/input/layout work; parent approval remains required.

Hooks must run outside queue/State/device borrows and masks, never invoke foreign
code, schedule, allocate or unwind. Counter increments use bounded relaxed
atomics, with no per-callback logging. Print a bounded cumulative snapshot at
most once per second outside those borrows; include native timestamp/sequence,
enabled diagnostic version and dropped/overflow status. Cross-producer counters
can move while sampled, so do not assert a globally atomic snapshot or sum
overlapping durations as exclusive CPU time. Add no unsafe sites.

If exact successful scheduler parking is needed after this pass, propose a
separate default-disabled scheduler observer at precheck/registration/resume.
Do not relabel owner wait requests or elapsed time as parked sleep, and do not
change scheduler/WaitDomain semantics merely to expose this distinction.

## Required qualification before a policy proposal

ARM regression controls must cover immediate/delayed/native jobs, cancelled
timers, a source racing the epoch snapshot, input-ready early return, the three
actual WaitResults, and no hooks under masks/borrows. Existing executor owner
and exact-deadline tests are the closest working examples. A disabled-observer
control must prove no diagnostic calls. Counter/example mutations must fail.

Run one matched diagnostic A/B/A2 on a single exact new source/profile/backend,
using the same physical usability and no measurement-time QMP contract. Retain
03 as uninstrumented evidence. Correlate host CPU with native job/wait/spin/WFI
deltas and the HTTP/SSE/GC confounds. Only then propose a bounded fix if a
specific native path is demonstrated; the shared refresh clock and browser
algorithms remain unchanged.
