# ADR0117: personality affinity and single-owner executor publication

Status: accepted for the documented ARM/KVM scope on2026-10-29 after independent
source/design review and final six-stage evidence reconciliation. See
[audit](../audits/2026-10-29-smp-final-source.md) and
[acceptance](../tests/runtime-performance/smp/ACCEPTANCE.md).
Native4=30.99, Linux4=30.20, native1=31.48runs/min; no artifact promotion.
Presentation-specific contention remains unmeasured. Owned native Rust worker
failure is isolated; arbitrary foreign/masked panic remains fail-stop. Frozen
owner-local decoder work is allowed, ADR0119 is withdrawn, and x86 remains oneCPU.

## Placement and unchanged inputs

Thread affinity is immutable from spawn through join. For production on four
CPUs, native UI, device coordination and engine owner stay pinned to CPU0.
Existing child pthreads are assigned CPU1/2/3 by a monotonic round-robin spawn
sequence. The focused foreign fixture deliberately uses ownerCPU1 and children
CPU2/3 to verify AP owner parking; it is not the production placement policy. Clone supplies entry/argument/TCB/stack metadata, not authenticated
raster/network/decoder role labels. The policy places all existing child workers
away from the engine without reading opaque argument memory or modifying the
archives. No semantic role is inferred from numeric pthread IDs. Initial owner
placement occurs before C++ initialization; never migrate a started owner.
One CPU collapses placement to CPU0. x86 retains one CPU behind the interface.

Thread registry admits authentic stack/TLS owners and reserves globally unique
identities under explicit synchronization. No raw pointer becomes stack/mapping
or Send authority. Parent/child publication, initial entry, upstream mlibc TLS
cleanup/didExit and native join retain ADR0073 ownership. TCB quarantine remains
until demonstrated quiescence; parallel execution does not authorize early free.

## Executor and ownership

Engine owner remains the sole consumer/run/destroy context for web tasks and
microtasks. Keep oldest-eligible ordering, nested pumping, cancellation, timers,
capacity and quit retirement from ADR0096. Producers publish queue entries and
wake epoch under an acquire/release lock, release it, then notify owner CPU by
SGI. Owner compare-before-park rechecks epoch through the same synchronization
protocol as scheduler wait registration. Wake-before-park, wake-during-park,
timeout and cancel must not lose work or execute it twice.

Typed cross-CPU submissions require Send captures. The existing C opaque triple
is not automatically Send: audit its actual producer/owner transfer and foreign
lifetimes before any cross-CPU activation, reject unsupported crossings, and
retain an explicit unsafe adapter contract. Callbacks/destructors run outside
queue/registry locks. Producers stop/join before final owner drain; nested active
stacks finish before deferred retirement. No serialized IPC or service daemon.

## Acceptance and limits

Stage4 tests parallel pthread TLS/entry/join, remote owner IPI from WFI, ordering,
capacity, shutdown races and explicit secondary worker panic without wedging
peers. Measure per-CPU placement/execution and lock/wake costs. Stage5 verifies
real Google consent/search/scroll and actual captures once per accepted candidate.
Stage6 reports native4, Linux4 stock multiprocess, native1 on identical recorded
QEMU/host pinning with the same Ladybird revision and 8GiB. Do not silently reuse
historical unpinned Linux30.49. Loss is valid and must be reported with a profile.
No default promotion unless native4 exceeds both fresh comparison scores.

Candidate archives, dependencies, mlibc pin and official benchmark remain byte
identical. No preemption, migration, x86 SMP, GPU, timer-latency optimization,
allocator replacement, Ladybird change or full component restart. All unsafe
changes require ADR-backed exact budgets and independent review.

## Construction reservations and stable metadata

Before multi-CPU admission, replace the personality thread adapter's RefCell
array with a mutex-owned registry. Reserving capacity is one locked transaction;
a fallible stack/TLS construction keeps its slot reserved. An edit moves the
actual owner into a lease while retaining copy-only identity/stack/TP metadata
in its slot. Other CPUs cannot reuse or edit that slot, but running-task lookup
must not lose its identity while a home dispatcher reaps another task.
Lease completion restores the owner and metadata under the lock; allocation,
foreign helpers, scheduler operations and owner destruction run outside it.
No new unsafe site or blanket owner Send assertion is required. This is a
prerequisite, not permission to activate the still-singleton scheduler on APs.

The implemented registry uses Records<Record,View,LIMIT>; no lock spans an
owner lease. run.n8VEn4d1 checks1024 reservations/edits on four CPUs, including
peer metadata visibility during an edit and refusal to reuse/edit a leased
slot. Host tests add4000 concurrent reservations. At1GHz the per-CPU workload
intervals are2349360/12350688/12353008/12351264 ticks, including barriers and AP
wait for CPU0 bring-up, not isolated mutex costs. Evidence is
stage4-thread-records.json. This still does not establish production AP pthread
entry or peer panic isolation: native scheduler references and admission hooks
remain sole-CPU until the next integration. No unsafe growth in this step.

## Authenticated home scheduler lookup

Homes<H> retains only atomic pointers to pinned permanent schedulers and copies
of SpawnTarget under per-slot mutexes. An unsafe constructor qualifies a fixed
foreground CPU authenticator with no migration or IRQ access. install checks
that the scheduler's target CPU equals that authentic current CPU and refuses
replacement. current loads only that CPU's slot with acquire ordering; target
copies remote spawn authority without dereferencing a remote Scheduler/Core.
Scheduler remains !Send/!Sync. The one-CPU facade admits a legacy scheduler only
at home0 when the registry has one CPU. Three new unsafe sites are budgeted in
kernel/scheduler/src/home.rs: constructor contract, Sync for the restricted
lookup service, and dereference of the permanently retained authenticated slot.
The focused stage4 integration retains its scheduler metadata permanently, as
production will; it still joins/releases task/stack/TLS owners off-stack. This
is not component restart or scheduler destruction evidence.

The home lookup host test adds four unsafe model-only sites (qualifying the
thread-local Host, registry, pinned scheduler and permanent retention). The
focused architecture fixture adds two sites for registry construction and
permanent scheduler retention. These are included in unsafe_budget.toml; no
unsafe Send implementation is added to Scheduler or opaque foreign captures.

Production native Services and personality thread Backend now retain Access,
which selects the unchanged local reference or Homes. Constructors accept either
capability and validate current home availability; every identity/wait/wake/
yield/exit/spawn/reap resolves the current scheduler through it. Existing caller
sites still pass their local reference, preserving their sole-CPU admission.
This interface conversion does not relax constructor/hook contracts or enable
AP foreign calls; selecting affinity, remote ready publication and home-side
reap remain required before those callers may pass a shared Homes service.

Measured checkpoint: run.9vT7yuoW uses home lookup for4096 real receipts,1024
per CPU, preserving TLS/current identity and off-stack task retirement. Mean
publication-to-receipt latency5820.03125ns (sum23838848ns), min1744ns,
max514752ns; unpinned focused workload includes registry Arc/lookup checks.
It is not comparable to an isolated IPI benchmark. Production Local-interface
regressions pass on ARM owner-ledger and x86 CXX; see stage4-home-schedulers.json.
The final stage4 acceptance markers remain absent until real foreign entry,
executor parked-owner IPI and secondary panic termination are demonstrated.

## Ready-owner handoff

Homes owns a preallocated bounded FIFO per CPU for TaskTransfer ownership, tied
to the exact WaitDomain used by installed SMP schedulers. Submission validates
the destination SpawnTarget and retains the package on rejection; it never
accesses a remote Core or performs serialization. Publication drops the FIFO
lock, advances the destination epoch with release ordering, then issues Notify.
The dispatcher snapshots that same epoch before drain/run and masks/rechecks it
before WFI, so an early consumed IPI cannot hide a pending task. Only the current
home may take packages; spawn and any owner disposal occur after queue unlock.
The queue bound limits pending submissions, not live scheduler slots; native
adapter admission must handle home spawn failure explicitly and never report a
runnable foreign child before its TCB/task/stack metadata is visible. No new
unsafe sites are needed for this ownership queue or the epoch notification.

## Native pthread publication and placement

The Clone ABI exposes entry/argument/TCB/stack cookie, not an authenticated
semantic worker role. All existing child pthreads therefore receive immutable
round-robin homes2/3 in the four-CPU policy; engine owner is reserved for CPU1
and native boot/UI for CPU0. This places existing raster/network/TLS/decoder/
request workers away from the engine without interpreting arbitrary argument
memory or changing the archives. The one-CPU Local variant keeps home0.

AllocateTcb reserves a home SpawnTarget before constructing TLS. Clone constructs
its ownership package, registers task identity and TCB, and publishes queued-live
metadata before releasing the record lease and submitting. Rejected submission
returns ownership for masked disposal and unregisters the never-started identity.
Only the home dispatcher drains, spawns and installs JoinHandle, before dispatch
can execute the child; reap only joins records belonging to the current home.
The unsafe foreign entry contract includes the real pthread caller's permission
to share its entry/argument with the child, permanent same-image code, retained
TCB/TLS, and upstream nonreturning cleanup. Numeric Entry fields alone are not
proof of Send ownership. The adapter remains unavailable to AP foreign callers
until actual per-CPU native context/stack hooks and tests qualify that contract.

The native remote adapter adds five unsafe call sites for qualified Send foreign
entry, pre-run task/TCB registration and never-started rejection cleanup. Native
Services adds one unsafe never-started removal API. Budgets grow by exactly
those sites; the new queue and dispatcher drain use safe typed owners. Rejected
submission is not reported as a joined thread, and its task registration has a
separate cleanup contract. Existing Local callers retain the previous path.

Queue host coverage qualifies two model-only Stack/Tls implementations (two
budget sites) and checks wrong-target/full rejection with unchanged owner IDs,
FIFO receive only on home1, empty retirement, and exactly two epoch increments
for two accepted submissions. Rejections do not publish epochs or lose owners.

## Focused immutable-archive integration image

The smp-foreign case selects four CPUs and8GiB through a separate closed network
launch contract. It retains the same76 archives, allocator bridge and resource
manifest as the candidate; it stops before any browser navigation or full run.
The existing focused Host path alone must fail its foreign pthread markers.
A personality-owned test caller will invoke the pinned public pthread ABI;
no pthread layout or Linux-shaped test interface enters native kernel services.
Initial runtime/constructors execute on ownerCPU1 with authentic guarded stack
and TLS. CPU2/3 drain actual owned child packages and reap on authenticated
retained dispatcher stacks; CPU0 alone continues device Runtime dispatch.

The focused caller uses four actual pthread_create/join pairs, two per worker
CPU. Each child checks its own __errno_location/pthread_self and fixed home
through128 cooperative yields; identities/TLS addresses must all differ. Rust
borrowed probe records remain live until all successful creates join. The pinned
pthread_t is an opaque __mlibc_thread_data pointer; null attributes avoid copying
any POSIX object layout into the kernel. Unsafe sites are confined to that
personality test ABI and the composition root's authentic image/TLS/runtime
publication and scheduler acquisition. The AP stack accessor authenticates
current CPU, zero dispatcher TP, readiness and actual SP within the image-owned
extent; native code additionally requires the exact registered dispatcher ID.
The foreign profile reserves16MiB per AP dispatcher to preserve the existing
8MiB/4MiB mapping-stack admission, without weakening it. All stack ownership is
retained; TLS quarantine is unchanged. Exact ceilings accompany implementation.

## Actual foreign-thread evidence

run.X8xTaDB4 completes native Host work but fails the new foreign gate, before
foreign integration. run.UzVsADGh passes the genuine public pthread ABI against
unchanged osrasterinterface01: ownerCPU1; homes2,3,2,3; four distinct errno slots
and pthread identities;128 cooperative yields each; four actual home-side
native joins/reaps before final markers. Constructor allocations and initial
owner/child TLS remain retained, so no empty-heap claim. The native composition
root uses26 unsafe sites; personality test caller7; architecture AP stack accessor
adds1 and main's entry adds1. Exact ceilings are in unsafe_budget.toml.

The new16MiB retained AP stacks satisfy existing Google mapping admission after
actual dispatcher identity, zeroTP, SP and image extent checks; CPU0 is never
assigned invented stack bounds. Local regression interfaces remain intact. The
new v6 contract differs from Googlev5 only in version and4CPU count. Eight focused
host verifier/launch tests pass, including malformed/duplicate worker evidence,
nonexclusive TLS, wrong homes and rejection by old single-CPU launch contracts.
The first policy run caught a missing unsafe function-pointer ABI count and was
corrected to the exact7 sites; no policy exemption. No archive was rebuilt.

Initial harness v6 admission and native compilation failures are retained apart
from guest acceptance. Early native guests stopped in expected duplicate-mapping
rejection: its optional browser diagnostic was redirected before the new state
owned a console. Guarding absent publication restores the original optional
behavior; the final guest passes unchanged mapping checks and reaches foreign
startup. Compact evidence: tests/runtime-performance/smp/stage4-foreign-pthreads.json.
Actual executor parked-owner wake and worker panic isolation are still required
before accepting stage4; this polling fixture does not establish either.

A follow-up deterministic test holds each parent prepare_stack record lease
while its target home attempts reap. Reap must ignore records without a native
JoinHandle, including parent-owned prepared and queued publication states. A
unique ticket is sampled before reap and acknowledged afterwards; the parent
retains its lease throughout, avoiding an unobserved probabilistic stress window.
The thread activation unsafe trait now explicitly requires shared exclusion and
authenticated fixed-home operations for SMP; Local remains sole-CPU. No unsafe
site is added by the checkpoint or handle-publication filter.

The first follow-up run.hf1os7Or reproduced Busy naturally while the proposed
checkpoint call was accidentally absent. run.8ytGzY7I passed actual threads with
the handle filter but correctly failed the final zero-checkpoint count. Neither
is controlled-window acceptance. With the call actually connected, unfiltered
run.sK0ZbELL fails Busy under a held parent construction lease; filtered
run.F0Mgyf7F passes all four held-lease/reap windows and the complete foreign
thread gate. Reap now selects only the current home's installed handles; parent
construction/publication and quarantined records are not native join candidates.
No lock is extended across a scheduler operation. Detailed separate records are
in stage4-foreign-pthreads.json; executor/panic acceptance remains outstanding.

## Shared native executor wake and actual AP idle

Extract the browser's native owner identity/WaitToken compare-and-park/notify
into a safe ExecutorWake adapter over Local or authenticated Homes. Both browser
and focused foreign executor use this same adapter; only the fixed owner waits,
while producers resolve their own home scheduler to wake its shared WaitDomain.
Owner-only browser RefCells remain owner-only; no blanket scheduler Sync or
opaque Task Send assertion is introduced. Browser Local callers remain admitted
only on their original CPU. Cross-CPU browser device ownership is still separate
integration work, not inferred from this wake adapter.

The focused foreign owner consumes64 actual executor captures, produced by the
four existing test pthreads in controlled FIFO order. Each producer waits until
the owner task parks and its dispatcher enters the real AP WFI path, then
transfers a Send Rust allocation through the existing unsafe foreign-task API.
Only CPU1 runs/destroys each capture. Physical SGI/WFI counts are sampled during
this executor phase before pthread joins, excluding later join notifications.
The AP idle path authenticates its retained dispatcher stack and CPU, masks
locally, rechecks the shared domain epoch, programs a real counter deadline,
then executes DSB/WFI. Counter-only IRQ return and mask restoration precede
all subsequent dispatch. CPU0 retains its existing device Runtime polling.
A watchdog deadline bounds missed-notify failure; timer fallback is not SGI
acceptance. No timer-latency tuning, preemption or migration.

The safe wake adapter adds no unsafe sites. The focused executor backend uses
nine sites: synchronized backend/NativeServices qualifications, two permanent
publication reads, two callback ABI declarations with two authentic payload
access/retirement blocks, and the qualified Send capture adoption. AP idle adds
one bounded assembly site; both are recorded exactly in unsafe_budget.toml.

Focused executor gate is now red/green on spark-3. run.R5FREZsy has the actual
pthread gate but lacks executor evidence; run.Kph3JI2R passes64 FIFO run/destroy
pairs on CPU1,65 actual AP WFI entries and64 SGI-observed returns. The initial
integration build failed on stale owner-field references and publication borrow;
it is retained separately from guest results. ARM single-CPU owner-ledger
regression run.7SJ371vu passes after the shared wake extraction. No browser
entry or arbitrary foreign-panic recovery is established by these fixtures.
Compact evidence: tests/runtime-performance/smp/stage4-executor-idle.json.

## Secondary owned Rust worker panic boundary (proposed focused gate)

The existing bootstrap catch boundary and fatal console borrow remain boot-only.
A separate permanent per-CPU boundary admits a monomorphic, owned Rust worker
operation on an authenticated native task. Its owner ThreadId is recorded before
entry; scheduling and nested entry are forbidden on that CPU until catch has
released the exception payload and reset local state. Other CPUs remain admitted.
The panic handler consults this local boundary before the legacy global bootstrap
PANICKING flag. No lock, foreign frame, borrowed component state or arbitrary C++
exception may unwind through this boundary. Outside-boundary and recursive panics
remain fatal. This does not introduce general component restart or recovery from
an arbitrary Ladybird callback panic.

The focused actual pthread callback on CPU2 invokes that owned operation, catches
its intentional Rust panic locally, verifies destruction and returns immediately
to the unchanged mlibc entry for normal thread teardown/join. During a destructor,
a peer pthread on CPU3 must acknowledge progress while unwinding is still active;
CPU1 must subsequently finish executor dispatch and CPU0 must finish supervision.
The failed operation is never resumed. Its terminal failure is recorded separately
from the thread's ABI return; normal C cleanup runs without a foreign unwind.
This safe scope adds no unsafe sites. The guest gate must first fail on missing
panic evidence; implementation and acceptance follow that red result.

Panic admission also checks SP against the authentic retained current child's
stack captured before entering the scope. AP exceptions use a distinct image
exception stack, so they cannot borrow the task's unwind permission. The initial
integration incorrectly consulted the old primary-only foreground predicate and
timed out in fail-stop on CPU2 (run.5bH3NMC1); it is not acceptance. The corrected
check uses the existing native stack capability and safe SP observation, adding
no architecture assembly or unsafe growth.

The owned-operation failure returns an explicit42 result through unchanged
mlibc pthread teardown; the owner requires actual pthread_join results42,0,0,0.
A normal null success cannot satisfy the failed worker's lifecycle check. This
value is test-owned application outcome data, not a new personality ABI.

Focused red/green outcome: run.RpDyF0AW rejects missing panic evidence. The
primary-predicate timeout above is retained. Corrected run.RVanwqtn catches the
owned panic with peer progress; final run.rhibMLqY additionally verifies actual
pthread_join outcomes42,0,0,0 and all native home reaps. Executor ordering, AP
SGI idle wake, TLS identity and held-construction-lease checks remain green in
that same guest. Policy and six verifier tests pass on spark-2. Compact evidence:
tests/runtime-performance/smp/stage4-worker-panic.json. This boundary remains
qualified for the focused owned Rust operation, not arbitrary foreign panic
recovery or production browser component restart.

## Production owner placement and device authority

Inspection of the closest working BrowserOwner path shows direct ownership of
NativeInput/NativeNet and direct scanout through the CPU0 BootstrapHost Runtime.
Keeping the initial engine on CPU0 preserves this actual device authority and
avoids adding a synchronous device request protocol merely to move the engine.
Only existing pthread task/stack/TLS ownership transfers to CPU1/2/3. Their
executor notifications target the CPU0 owner through the same shared WaitDomain.
This supersedes the original proposed production ownerCPU1 policy; the focused
ownerCPU1 guest remains useful AP idle evidence. No running thread migrates.

Integration must authenticate the calling CPU before any initial-scheduler
access: the current mapping_stack/terminate paths currently dereference CPU0's
Scheduler directly and cannot run on APs. Native backend, thread backend and
BrowserOwner must all receive Homes; AP dispatchers drain/reap only their own
children, using authentic retained dispatcher-stack bounds. CPU0 keeps input,
network polling and scanout. All terminal paths retain component owners. A
focused image must construct the real BrowserOwner with actual devices and
exercise its shared executor/foreign workers before any full browser run.

Placement is now stored immutably at native thread Backend construction from
authentic owner-home/topology. Pure tests cover production1/2/3, focused2/3,
legacy0 and rejected topologies; run.34fDTtS3 preserves the actual foreign
AP-owner/idle/panic gate. New smp-browser-owner uses the same authenticated v6
4CPU/8GiB launch contract and immutable archives. Initial run.mSNjGX8A passes
real BrowserOwner construction and owner-ledger but fails missing per-CPU SMP
evidence. It never enters Ladybird. This is the integration RED, not stage4
acceptance. Host policy and explicit launch-contract rejection tests pass.
Evidence: tests/runtime-performance/smp/stage4-browser-owner.json.

The production composition root retains a WaitDomain and authenticated Homes,
installs CPU0's scheduler before AP release, then waits for all three permanent
AP schedulers before creating the initial browser task. AP loops use the real
Host idle path, drain/reap only their own native child handles and never access
CPU0's device State. Browser constructors and exports resolve current-home
Access. Initial device/engine task remains on CPU0; no device owner is Send-cast.
The new composition root budgets six unsafe sites: scoped start contract, permanent
state publication read, Homes qualification, authentic scheduler construction,
pinned scheduler retention and actual architecture start_host call. Browser
activation adds one qualified start call. No component unsafe is introduced.

The actual BrowserOwner focused probe uses its installed Runtime, real device
poll hooks, native wait/notify and genuine mlibc pthread calls. Four workers on
1/2/3/1 transfer64 owned Send captures; CPU0 alone executes/retires them. Require
64 remote notify calls, at least64 wait entries, stable isolated TLS/identities,
actual joins and four native reaps before stopping APs. This adds seven unsafe
sites for permanent owner publication read, two callback declarations, two
paired payload access/retirement blocks, enqueue ownership and public ABI probe
entry. No mock NativeServices or alternate executor backend is used.

## Production CPU0 idle

The initial real BrowserOwner guest passes64 captures and actual workers but
still polls CPU0 between scheduler rounds. Require a separate failing guest
criterion for primary WFI/SGI before replacing that polling path. Preserve the
real Runtime timer owner: BootstrapHost arms its existing primary timer through
Runtime::arm_timer, under the real local mask and its existing State admission;
no secondary code borrows device State. After rechecking the shared WaitDomain
epoch, release all State/lock borrows before DSB/WFI, restore the mask and count
actual delivered SGI. The existing short device-poll deadline remains unchanged.

Retain the already-owned primary SGI Binding permanently and expose only its
immutable counter reference to the private browser composition root. A mutex
publishes that reference after start_host, before browser tasks. This is not a
new numeric interrupt capability or second binding. Architecture adds one WFI
assembly site, budgeted in smp.rs; Host and composition code remain safe at this
step. The focused producer waits for each primary idle entry before publishing;
SGI/WFI evidence is sampled during executor drive before pthread joins.

Measured integration checkpoint: run.9TS2Kg1h passes the real BrowserOwner,
actual four pthreads on1/2/3/1 and64 FIFO captures, still with polling CPU0.
The strengthened primary-idle gate rejects run.9zcBRzsO for missing WFI/SGI.
run.LubO4Fa0 passes the full focused gate:65 WFI entries,64 SGI-observed returns
during executor drive before joins,64 remote notify calls and65 wait entries.
Native Home-side reaps reach4. Actual Runtime timer ownership is preserved.
Single-CPU owner-ledger run.nsydQ26W and AP-owner/panic run.6l2ipqF1 pass after
the change. Seven SMP verifier tests and policy/native-contract checks pass.
The first Homes-only run.YUXdMOoR is retained separately: real owner/ledger and
CPU admission worked, but its prefixed startup marker and absent worker probe
correctly failed the stricter acceptance. No full engine entry has run yet.

## Host comparison affinity

The explicit full-browser cases are browser-google-smp and
browser-speedometer-smp. They select the same v6 4CPU/8GiB launch bytes as the
focused network SMP images, preserving the old1CPU cases and default image list.
No candidate archive or benchmark content changes.

The host harness accepts explicit vCPU cores plus one separate emulator/I/O core.
QEMU starts stopped; after capabilities it queries actual CPU thread IDs and
holds cont until an owned-child-only helper validates process parent/identity,
CPU count, original allowed mask and distinct physical cores. It pins the main
thread first, then every vCPU to its selected core and other threads to I/O;
readback is mandatory. Evidence retains binary hash, process start time, topology,
QMP identities and before/after affinity. Failure rolls back surviving threads
and never resumes the guest. The same helper is available for the Linux runner.
This is host setup, not guest IPC or a scheduler policy change.

Focused source inventory verified ten actual prepared source hashes against the
candidate's preparation manifest (frozen-capture-contracts.json). In particular,
CoreLoop coalesces wakes with acquire/release atomics, ThreadEventQueue protects
its owned event queue with a pthread mutex, and RenderingThread retains atomic
ThreadData across owner callbacks with mutex/condition command handoff. GC/Core
timers and ImageCodec remain owner-local; ImageCodec does not create a dedicated
decoder pthread in this candidate. Preserve that semantics rather than asserting
arbitrary captures are Send or inventing worker roles. This is a source inventory,
not independent audit or full upstream concurrency proof.

The actual BrowserOwner fixture must additionally complete a1024-round ring via
public unchanged mlibc pthread_mutex/condvar calls before executor exercise.
Use opaque64-byte, pointer-aligned public types from the pinned bits/pthread_types.h
and bits/pthread_sizes.h, not implementation fields or a reproduced libc lock.
Initialize on the parent, retain addresses until all joins, destroy afterward.
Only C calls mutate the UnsafeCell storage. Record receipt count and reject a
missing condition-wait path. No dependency/archive/header changes are permitted.

Public pthread synchronization gate: RED run.lMUAvsWT rejects missing evidence;
GREEN run.AaZ3hzDM completes1024 ordered mutex/condition transfers and2095 actual
condition waits, followed by64 owner captures,69 WFI entries and64 SGI returns.
AP-owner/owned-panic regression run.AytHcC3p passes with the same new probe.
Seven SMP verifier tests and source policy pass; unsafe budget is unchanged.
See stage4-pthread-sync.json. Full Google4 run is the next acceptance gate.

Stage5 run.vFgvm3FO renders actual Google consent, accepts physical reject/search
input and renders/scolls results at4CPU8GiB on host5/6/7/8:9. Five captures and32
input ACKs are retained in stage5-google/acceptance.json. Manual inspection is
separate from the intentionally unverified diagnostic harness and host-signal
stop. No Speedometer claim follows from it.

Linux comparison launch will retain the existing prepared disk/firmware and
stock multi-process binaries, changing the performance profile to explicit4CPU
only when requested. Pinned launches run QEMU as an owned stopped subprocess,
query CPU thread IDs, invoke the identical xtask/qemu_affinity.py protocol, then
cont. Legacy unpinned profiles remain available. Preserve old VM launch/identity
records before graceful shutdown; never overwrite an existing live VM.

Matched Linux setup now boots actual4CPU/8GiB with vCPU threads pinned5–8 and
all emulator helpers on9 before cont. QEMU SHA256 matches the native pinned
image. The guest reports4 CPUs/7919MiB/zero swap and actual960x668,DPR1; retained
stock multiprocess executable hashes match the pre-reboot snapshot. The original
one-CPU VM was gracefully powered off after retaining its launch identity and
firmware state. Expired fixture TLS and non-reusable request logs were corrected
before scored work. No compiler or upstream source change accompanies this setup.
The native flat-PC capture reads the authentic affinity record and samples all
actual vCPU thread IDs, with per-CPU distributions retained by the existing parser.

## Audit disposition and scope direction (2026-10-28)

Independent review in audits/2026-10-28-smp-review.md rejects full acceptance:
production panic isolation, normal console contention and actual named service
placement remain blockers. Focused owned-panic success is not production failure
isolation. User subsequently delegated the choice of a sound longer approach;
we selected explicit native Send tasks with owned service inputs/results, keeping
all frozen archives and owner-only web/GC tasks. This relaxes the original
existing-pthread-only implementation policy, not the immutable-archive rule.
Service relocation requires a concrete typed ownership boundary and focused
red/green tests. Frozen ImageCodec's owner-local callback cannot be moved whole;
if its existing ABI cannot expose separable work, retain and report that limit.

Console correction plan: emergency diagnostics remain try-only. Normal foreign
stdout may wait for a peer's bounded console critical section; no callback,
scheduler operation or Host/IRQ lock acquisition occurs while holding console.
Reproduce the defect with actual public mlibc write on a worker while CPU0 holds
the diagnostic console. The probe must observe contention before releasing the
holder, then verify the write returns and the existing executor/joins complete.
No unsafe-site growth is needed. Do not infer safety by dropping stdout silently.

Console overlap: controlled real mlibc write RED run.HUtDnHx8 exits the guest;
GREEN run.IsPOfoVq returns stdout and completes64captures/4joins. Independent
recheck found the same fatal-on-busy pattern in stage logging; shared mandatory
foreground_console now covers both stdout/stages, while emergency diagnostics
stay try-only. Final run.k2ULjbrT passes; lexical budget unchanged. See
stage4-console.json. Production panic and service ownership remain open.

## Generic placement correction (2026-10-29)

Fixed affinity means selected once from discovered topology at spawn and retained
through join. It does not mean a physical CPU number is encoded in a service.
The existing Placement admission accepting only(1,0),(4,0),(4,1) must be replaced
by a topology/eligible-CPU policy usable by any caller. Service/device authority
must bind to the selected home, with the same checks for every valid home; HTTP
may not intrinsically require CPU2. Callers choose policy; native schedulers do
not know Ladybird, engine/raster/network/decoder names. Single-CPU operation uses
the same ownership interfaces with cooperative tasks sharing their home.

The one-PNG codec gate intentionally compares fixed fixture homes2/3; those
numbers belong to its test and do not define production decoder placement.
Production plugin integration waits for the topology correction and guest gates.

Selected-device-home implementation gate: move the focused native HTTPS/Manager
fixture to CPU3 while its independent foreign pthread fixture retains homes2/3.
The old production CPU2 checks must reject this guest before qualification. Then
bind RuntimeDevice and native HTTP clock/entropy capabilities to the selected
home. Bootstrap PCI/config authority remains CPU0-only and permanently revoked
after transfer, even when the selected runtime home is CPU0. No unsafe growth.

## Shared-home acceptance profile (2026-10-29)

Add explicit1CPU/8GiB focused BrowserOwner and Speedometer profiles that compile
the same native-smp/browser-smp service composition as4CPU. Reuse the existing
pinned1CPU large-browser launch contract; this is a test configuration, not a
new scheduler CPU-count restriction. Existing4CPU focused fixture keeps its
remote console/SGI/panic gates. The1CPU fixture instead requires four genuine
pthread children on home0, public mutex/condvar and64owner deliveries, native
HTTP device home0 and actual shutdown/join. Do not assert remote IPI/peer panic
progress on one CPU. Same-home producers yield through the existing scheduler;
no browser/dependency implementation changes. Qualify this before the1CPU
same-source browser comparison.

The focused profile is qualified by `stage4-browser-shared.json`: four genuine
pthread children on home0, distinct TLS/identities (128 rounds each), 1024 public
mutex/condition rounds, 64 owner tasks and retirements, 65 waits, native HTTPS
54-byte response with nested owner dispatch, and HTTP join0/complete shutdown.
The four-CPU regression retained 64 remote notifications, WFI/SGI, console
contention and worker panic/join42 gates. Three retained red runs distinguish
launch-label mismatch, four-CPU-only fixture rendezvous, and absent harness
HTTPS server; none is presented as a repaired OS scheduler/network defect.
The existing CPU0 startup self-SGI and timer proof remain required. No remote
IPI or secondary-panic claim follows from the shared-home test. Full browser
cold navigation and final paired performance acceptance remain outstanding.


## x86 Goal1c admission boundary (2026-10-30)

x86 uses the same fixed-home Homes and WaitDomain contracts as ARM. CPU0
retains its actual device Runtime, IRQ IDT/bindings and timer; APs receive private
controller/deadline/IST/token state. Secondary Host calls use shared health,
read-only counter and serialized mapping owners, without borrowing mutable
CPU0 device State. GS stays CPU-local; FS selects authentic ABI task TLS.

The preserved four-CPU desktop/HTTPS closure passes in `run.SAUljzXS`, together
with real all-AP public pthread entry, isolated mlibc TLS/identity, mutex/condition
waits, joins, Rust owned worker panic and source2-to-owner0 executor notification.
The scheduler's million-wake gate and all16 existing one-CPU image verdicts also
pass. The single-owner executor compares before park through the same WaitDomain
protocol and runs/destroys captures only on its authenticated owner. No x86 cfg
is added to shared scheduler, executor, personality or service implementation.
Original x86 Browser archives remain pinned; historical source fixtures name
exact pinned bytes without rebuilding archives or fabricating provenance.

**x86 concurrency under KVM is unverified.** TCG round-robin delivery and forced
handoffs establish protocol checks only. A future x86 hardware KVM run must
exercise simultaneous producers and owner wake/park races, retain exact
per-home pthread TLS/stack/identity and join evidence, show peer progress during
native worker unwind, reject stale/foreign IRQ tokens, and complete the same
preserved desktop/HTTPS case. Both xAPIC and x2APIC delivery need evidence; no
x86 performance result is required or claimed by Goal1c.


## Preserved x86 archive acceptance interpretation (2026-10-30)

The user confirmed that workers on CPUs1–3 means the fixed placement policy
plus the genuine public-pthread fixture on all APs. Preserve the archive's
existing engine execution semantics; do not add C++ Browser parallelism. Trace
fixture entries separately from later archive-created pthread entries. Four
fixture children must authenticate their actual FS TCB and home, retain isolated
TLS across128 yields each, complete1024 public mutex/condition turns and four
real pthread_join calls. The CPU2 native panic must return42 through ordinary
mlibc teardown, with one owned destructor and CPU3 progress during unwind.
The untouched Browser then must pass its complete desktop/HTTPS/QMP closure
and demonstrate actual HTTP publication on home2 waking the owner on home0.

The genuine pthread/panic fixture passes in `run.diCKSkvr`; that run's later
Browser interaction fails on an allocation. The full four-CPU desktop/HTTPS
closure and fixture both pass in `run.SAUljzXS`; the earlier allocation failure
is retained as an unresolved observation during final regression audit.
The executable classifier requires both phases and rejects missing/duplicate
fixture homes, live TLS identities, joins, panic or remote wake records. It
permits address reuse after the fixture's actual joins and retirement; a reused
TCB address alone is not evidence of two simultaneously live TLS owners.


The neutral service-adapter regression passes on ARM/KVM in four-CPU
`run.tXyt2yml` and one-CPU shared-home `run.mdpLL3PM`. Its executor fixture now
counts only synchronous notifications belonging to its enqueues and injects64
real source wakes independently; unrelated device notifications cannot falsify
the exact64-delivery proof. Its HTTP panic destructor explicitly wakes all
required peers0/1/3 before waiting for their dispatcher progress, including an
already-parked CPU0. The real thread/TLS/mutex/condition/joins and64 owner
deliveries remain required in both modes, with remote IRQ/SGI/panic requirements
only in the four-CPU case. No production scheduling rule or archive changes.

Native x86 C/C++ images now compile core/alloc/compiler-builtins with the
checked-in SysV SSE2 target. The upstream bare-metal softfloat ABI exported
public math names with integer-register calling conventions, incompatible with
the preserved archives; this corrupted bounds/gamma calculations. Native startup
tests actual linked math symbols through an assembly SSE caller before IFUNCs
or constructors, returning an explicit `NativeMathAbi` error on mismatch. The
softfloat negative is executable and fails without accepting a timeout.
BSP/AP assembly initializes FP state before any hardfloat Rust instruction.
Cooperative switches preserve SysV control state, while data registers remain
caller-saved; assembly IRQ/NMI handlers still touch no FP/SIMD state. No archive
or browser worker-count change is involved. See `tests/browser-usability/`.
