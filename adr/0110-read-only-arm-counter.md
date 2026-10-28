# ADR0110: separate immutable counter reads from mutable Host transactions

Status: retained general clock-service improvement; focused tests and native
clock/interaction checks pass. No proven Speedometer gain.

The retained native clock probe measures about77ns per public monotonic read,
versus about22ns in the Linux comparison. Whole-window sampling attributes much
CPU time to Host::now_ns, but includes unscored waits; this is not a predicted
Speedometer gain. The implementation targets the general clock service.

Linux v6.17's vDSO reads timestamp/counter data under a read sequence and retries
if mutable timekeeping data changes. ARM's hardware accessor reads the virtual
counter. References inspected:
- https://github.com/torvalds/linux/blob/v6.17/lib/vdso/gettimeofday.c
- https://github.com/torvalds/linux/blob/v6.17/arch/arm64/include/asm/vdso/gettimeofday.h

AluminOS's existing timer contract is narrower: one permanent foreground CPU,
no migration, stable authenticated physical-counter frequency/epoch. Its scale
is immutable. A CounterReader derived only from the initialized GenericTimer
retains that scale and permits reads, not timer programming. Host stores this
capability outside UnsafeCell<State>; a read never borrows mutable device state.
No Linux code is copied, and no approximate conversion or new clock epoch is used.
The original ISB/MRS sequence, exact TickScale arithmetic and overflow errors
remain. Deadline programming and x86 clock reads retain their existing paths.

HostAdmission retains compare/exchange acquisition and release for every mutable
State borrow. Read-only counter admission rejects an observed live transaction
and sticky host poisoning. Transaction drop publishes poison before releasing
admission, including unwind; later successful transactions cannot clear it.
Foreground foreign-entry checks read a published eligibility bit instead of
borrowing State. Every State transaction publishes the exact existing predicate
(poisoned=false, IRQ depth=0, work depth=0) before releasing admission, including
unwind. An active transaction is rejected regardless of the previous bit. These
reads cannot interleave a foreground writer under the sole-CPU/non-scheduling
contract. Nested callback entry/exit updates are published before callbacks run;
IRQ masks remain permitted as before. Platform CPU/IRQ identity checks remain
unchanged and precede this Host query. ClockRead does not grant scheduling, ISR or concurrent
Host authority. The existing sole-CPU constructor contract means no other
foreground transaction can intervene during this non-scheduling read; assembly
IRQs only touch their existing atomic counters. No reference to State escapes,
one unsafe shared-State read is removed, and CounterReader is not Send/Sync.

This is not general SMP clock admission. Future migration or mutable frequency
support requires an appropriate synchronized clock contract. Wall-time origin,
TLS validation, timers, poll deadlines, benchmark code and Ladybird archives are
unchanged. Acceptance requires focused admission/poison tests, source policy,
actual ARM clock monotonicity/calibration and browser behavior, followed by an
unprofiled Speedometer run. A lower polling cost alone does not complete the goal.

First native run.GC9tOs0L verifies the counter-only split:256pairs/15loopcells,
about67ns/call, Google HTTPS rendering and QMP scrolling. No new browser score
is inferred. The subsequent foreground-publication change passes5 focused tests,
including callback-depth transitions and sticky poison; native verification in run.wOGgPtMw passes at about30ns/call with actual Google
search and scrolling. Both diagnostic runs reached their original120-second
deadlines; specific probe/interaction evidence is separate from whole-run status. Failed aggregate test-harness compilation and lock setup
attempts remain distinct from the passing focused run.

Source-policy correction: the initial shared-Host target_arch selection was
rejected. Architecture Runtime now returns Option<CounterReader>; ARM supplies
the admitted capability, x86 returns None with an uninhabited reader type.
Shared Host matches that capability without architecture selection. The x86
owned-clock path remains unchanged. Corrected source policy passes on Spark2,
and x86 threads compile/link passes in run.yEvkyofN. run.TiFJm014 was stopped
before benchmark Start because its source preceded that correction; no score.

Final corrected clock run.s6xY2gU5 passes256pairs/15loops at30.11ns/call and
stops after the marker with identity evidence. Corrected combined Speedometer
run.Qthnenh9 completes29.25 (480steps, same30knownerrors), below allocator-only
29.43/29.60. The clock/interface change remains enabled as a general subsystem
improvement: lower clock-call cost and removal of a shared-State borrow have
value independently of Speedometer. The user explicitly clarified that a score
increase is not required for every OS improvement. It is not claimed as a browser
speedup; isolated CPU-feature comparisons retain the earlier clock baseline to
avoid mixing variables. The end-to-end performance goal remains outstanding.
