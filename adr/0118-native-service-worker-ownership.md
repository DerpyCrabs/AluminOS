# ADR0118: owned native service work on fixed CPUs

Status: the original six-stage ARM/KVM snapshot was accepted on2026-10-29 after independent
source/design review and evidence reconciliation. Current Goal1b/performance
candidate acceptance remains pending; later IRQ, allocator, observer and TLS
changes are not covered by that original disposition. See
[audit](../audits/2026-10-29-smp-final-source.md) and
[acceptance](../tests/runtime-performance/smp/ACCEPTANCE.md).
Prior six-stage controls: native4=30.99, Linux4=30.20, native1=31.48runs/min.
The historical Goal1b control below recorded native4=31.02; it is not the current
candidate's regression control. No artifact promotion.
Presentation-specific contention remains unmeasured. Owned native Rust worker
failure is isolated; arbitrary foreign/masked panic remains fail-stop. Frozen
ImageCodec creates no decoder thread: owner-local decode is an archive-ABI
limitation, not a placement policy. ADR0119 is withdrawn, and x86 remains oneCPU.

## Problem and selected boundary

The immutable browser adapter creates a raster pthread, but its native HTTP/TLS
Manager and ImageCodec callback run on the engine owner. Round-robin placement
cannot move work for which no pthread exists. Moving arbitrary foreign captures
would violate owner/GC semantics. Keep CPU0 as engine/UI/device owner until a
specific device ownership transfer is proven; never widen generic Host admission
or mark all foreign pointers Send to manufacture parallelism.

Separate native HTTP/network/TLS ownership from desktop State. Native requests
already have owned method/path/header/body buffers and typed request IDs; move
those owners into bounded Send work. Deliver owned Completion values back through
the existing single-consumer owner executor, preserving per-request event order,
exactly one terminal completion, cancellation and shutdown. No serialized IPC,
message bus, daemon, replacement fd/socket API or extra payload-copy transport.
Owner-local C++ callbacks still execute/destroy on CPU0. Capacity is reserved
before accepting a foreign request; asynchronous failure is an explicit owned
completion, not a lost ID or synchronous foreign callback on a worker.

## Device and Host prerequisite

Prefer transferring the complete initialized NativeNet/Manager to one fixed
native service CPU (CPU2 initially), rather than copying packets through a proxy.
That requires a genuine one-time ownership transfer, not just an unsafe Send
implementation. Current NativeNet contains affine retained PCI/DMA authorities;
Host::device_access uses CPU0-only State. Introduce and test a narrowly admitted
network-device path before service placement. Keep initialization/reset/config
admission on CPU0. Runtime MMIO/queue operations must authenticate the fixed
network owner and retain existing DMA publication/volatile access rules.

Any State touched by both CPUs must gain explicit exclusion which distinguishes
same-CPU reentry from peer contention; local IRQ masking is not sufficient. Do
not let APs access the Runtime/device fields generically. Retained queue backing,
BAR/domain authorities and exclusive driver ownership must survive failure;
quarantine published DMA memory rather than freeing or reusing it. Record every
new unsafe qualification and lexical budget before implementation. Driver/core
component crates remain forbid(unsafe_code). x86 may retain inline single-CPU
execution behind the same service interface.

The handoff consumes a narrow runtime-device capability, not the affine Device
or a general Host reference promoted to Send. Before publication it revokes CPU0
runtime access, freezes the admitted BAR/DMA extents and fixes CPU2 as owner.
Configuration/reset access cannot coexist with that capability. Runtime access
must check fixed-home authority and sticky device health without expanding
generic Host::with admission to secondary CPUs. The exact capability and its
unsafe proof remain implementation prerequisites, not properties of today's
NativeNet.

## Production failure boundary

A reusable owned Rust worker boundary may unwind only native Rust frames. Enter
it with authenticated current task/stack identity, outside foreign calls and
kernel critical sections. All acquired Rust guards and owned operation values
must unwind before publishing failure. A panic while a logical service operation
is partially complete invalidates that service owner; do not resume its mutated
state as if it were healthy. Stop accepting work, retain/quarantine live device
backing and send explicit terminal outcomes for accepted request owners. Other
CPU schedulers, engine owner and unrelated components continue. Full restart is
separate work.

Initially recover only pure owned Rust operation frames outside Host/device
critical sections. NativeNet::poll/transmit currently hold a Host mask across
their calls, including receive callbacks. An outer catch does not make panic
inside those calls recoverable: such a failure remains explicit fail-stop until
each intervening guard has a separately reviewed unwind contract. The worker
must exit the catch scope before scheduling. A whole-State catch around the
existing masked poll is not an implementation of this design.

TLS clock/entropy admission also needs a native operation contract. The current
browser_guest TlsClock/TlsEntropy call context_ok, which depends on
native_threads_allowed; that query intentionally rejects scheduling while an
owned panic scope is active. Do not relax that scheduler prohibition to obtain
TLS entropy/time. Give the admitted service operation separately authenticated
clock/entropy access, retaining fresh wall-clock validation and secure entropy.
Test these calls inside the operation boundary, not only before entering it.

The supervisor owns an independent bounded registry of accepted request IDs,
outside the consumable Manager/operation state. Manager::drop emits no terminal
events, and shutdown must not be called on a partially mutated failed Manager.
Admission reserves a registry slot and terminal storage. Completion, cancel,
shutdown and panic arbitrate terminal ownership in that registry; exactly one
terminal outcome consumes each accepted ID. Failure permanently closes admission
and drains these reserved terminal outcomes after operation destruction.

Input capacity alone is insufficient: response bodies create variable numbers
of events and the current executor treats capacity exhaustion as fatal. Bound
typed output storage, apply backpressure before producing more output, and retain
terminal capacity independently of body events. Use one reserved owner wake/drain
notification for this service, with recheck-before-park and real IPI wake; never
infer an executor reservation by observing its current free capacity. Owned
buffers move through this storage without payload cloning or a byte protocol.
The existing executor needs an explicit reservation contract if its queue is
used for that notification. All foreign callback run/destroy remains on CPU0.
Transfer HTTP headers as owned native Header buffers; create foreign Header/Bytes
descriptors only after receipt on CPU0. Today's Completion::Headers stores raw
self-referential descriptors and is not the cross-CPU Send payload. Do not add
unsafe Send to that personality representation to bypass this distinction.

Do not clear global PANICKING and jump out of arbitrary C++ stacks. Do not bypass
mlibc exit/join bookkeeping for a foreign pthread. The existing monomorphic test
operation remains a fixture until an actual production native worker uses the
reusable boundary and an injected failure proves cleanup, terminal publication
and peer progress. Unqualified foreign faults retain their explicit fail-stop
scope; no generic C++ recovery claim follows from this design.

## Decoder limitation

Frozen ImageCodec asserts owner context and retains an owner promise in its
callback. Its whole callback is not Send. First inventory any existing ABI that
can separate owned input bytes/decoded output from promise delivery. If none
exists, off-owner decoding is impossible through that ABI without changing a
frozen adapter. Retain owner-local decoding until a separate reviewed OS adapter is qualified;
no source patch or new decoder algorithm is authorized by this ADR. ADR0119
records the subsequently discovered public ImageCodecPlugin installation boundary
and the proposed separately compiled personality adapter over frozen decoders.

## Ordered red/green gates

1. Shared production worker boundary: actual owned native operation panic,
   destructors and terminal result, real secondary scheduler and peer progress.
   The supervisor must terminate several accepted requests exactly once, reject
   later admission, and survive full input/output storage with cancellation and
   shutdown competing with failure. Pure Rust recovery does not qualify masked
   device-operation recovery.
2. Initialized network device handoff: failed unauthorized-home access, then
   correct fixed-home MMIO/DMA queue progress against the real HTTPS fixture;
   concurrent primary input/display service remains live.
   CPU0 and another AP are denied after handoff. Injected failure after DMA
   publication retains its pages without reuse and stops new device submissions.
3. Native request/TLS worker: owned request acceptance, complete ordered response,
   cancellation/terminal exactly once, capacity and panic/quarantine tests with
   real cross-CPU owner wake. Record role/home and timing/copy accounting.
4. Integrate into real BrowserOwner; verify public foreign request ABI and real
   owner event delivery in a focused image. Audit frozen-capture assumptions again.
5. Only after these gates, a new accepted candidate gets one Google and one
   official Speedometer run plus matched controls as required. Initial comparison
   scores remain attached to their older immutable source snapshots.

Out of scope remains preemption, migration, x86 SMP, GPU, allocator replacement,
timer-latency optimization, upstream archive edits and full component restart.

Independent draft review2026-10-28 identified the masked-poll unwind restriction,
supervisor terminal ownership, output backpressure/reservation, narrow device
capability and inseparable decoder ABI as acceptance prerequisites. The clauses
above incorporate those findings; this ADR remains draft and both architectural
blockers remain open until implementation, guest evidence and re-review.

The first implementation gate uses a native scheduler task (no mlibc/C frames).
Scheduler reports its retained current task identity and validated stack extent
as a value snapshot; no numeric caller registration or stack borrow is accepted.
The composition root's private run_owned consumes a Send + 'static operation and
returns an owned Send result. Its per-CPU boundary excludes scheduling throughout
execution/unwind, checks the authentic live stack and zero Host mask depth, and
routes only that scope's panic before touching the legacy global PANICKING flag.
A recursive/masked panic remains terminal. Catch success does not authorize reuse
of failed state: operation captures are consumed/dropped, and a distinct caller
supervisor must own terminal publication. The initial focused gate proves only
this prerequisite, not production HTTP panic isolation or ARCH-SMP-001 closure.

First prerequisite evidence: stage4-native-operation.json retains the original
catch-only guest timeout, corrected native scope, strengthened unwind-time peer
progress, and reviewed ClockIrq-only signature with successful owned returns
before and after panic. Final native run.OgOTvMnJ joins CPU2 with Exit42 while
CPU0/1/3 progress during its destructor. The existing real-pthread fixture now
uses the same boundary instead of a separate test-only panic router; run.ykb7L7ew
preserves mlibc exit/join and executor evidence. No archive changes or new unsafe
sites. Independent source review found no prerequisite blocker and requested the
implemented Host restriction. Masked/recursive/scheduling misuse remains fail-stop
and is not recoverable service failure acceptance. Supervisor accounting, real
HTTP use and the device capability remain pending; ARCH-SMP-001 stays open.

Supervisor storage design before implementation: the HTTP component owns a
bounded typed input queue, an independent accepted-key registry and a FIFO of
owned output. Construction reserves N request slots and M+N completion slots.
At most M nonterminal output records may be queued; the remaining N slots are
reserved for one terminal outcome per accepted request, even if body output is
full. Terminal publication is allocation-free. A request slot retires only after
worker resource acknowledgment and completion of its owner delivery lease;
globally monotonic keys prevent stale results from targeting a reused slot. Failure closes admission and publishes a
terminal for every still-live key without touching the destroyed Manager. Existing
terminal outcomes win against later cancel/failure, and queued response records
precede their terminal in the same FIFO. Native header buffers cross this queue;
foreign descriptors are constructed later on the engine owner. The caller holds
one explicit lock around these bounded metadata operations and notifies outside
that lock. This does not itself provide an executor-slot reservation or authorize
foreign callbacks from poll; that integration remains separate.

Independent supervisor review found the queue-local prerequisite sound, but
required lifetime bounds through actual worker cancellation and owner delivery.
Strengthen the protocol before integration: cancellation publishes its terminal
but keeps the accepted slot until the worker acknowledges releasing its operation.
A worker failure acknowledges all work only after its owned operation/Manager has
been destroyed. Shutdown alone does not imply worker quiescence. Completion
extraction returns a noncloneable delivery lease; data counts/bytes and terminal
retirement remain reserved until the owner completes that lease after callback.
Multiple bounded leases permit nested owner pumping; a single global outstanding
callback would risk deadlocking nested web work. Monotonic globally unique request
keys distinguish different Supervisor instances without any serialized namespace.


Supervisor evidence: stage4-request-supervisor.json retains a negative control
omitting failure terminals (explicit guest FAIL), an initial queue-local pass,
and a second red/green pair proving reservations through delayed worker release
and delayed owner delivery. Final run.G1xniajS passes actual four-CPU arbitration,
owned operation unwind, retained Body identity, four exact terminal outcomes,
stale-result rejection and both lifetime limits. Five hosted protocol tests and
seven verifier tests pass on spark-2; source policy passes with zero unsafe growth.
Independent source review found no remaining prerequisite blocker. The worker
must still acknowledge real Manager/session destruction, owner callbacks must
preserve FIFO, and owner teardown must complete outstanding leases. These tests
transfer typed Work; they do not fake an HTTP response or prove a moved device.
The next gate is a narrow runtime-device capability and actual HTTP integration.

Runtime-device implementation contract (independently reviewed 2026-10-29):
prepare an immutable BAR lease from authentic retained Host mappings on CPU0;
then consume NativeNet, revoke its old Host claim paths, and publish fixed home2
with a Boot-to-Fixed compare-exchange. Quarantined is terminal and cannot be
replaced by publication. FixedNet is Send only at this narrow initialized boundary,
never Sync, and exposes no Driver, PCI configuration, reset or reclamation API.
Validate home and sticky health before entering Driver (before DMA queue access),
and again at runtime BAR access. Old BAR/config/DMA paths are denied after
revocation; a stale BAR drop cannot release the retained runtime reservation.
The runtime lease retains bounds, alignment, volatile accesses and DMA barriers.
PCI command/decode and mapping lifetime are frozen by revocation; the generic
claimed-span exclusion continues to reject firmware PCI/MMIO aliases. Global
Host poison is observed atomically without borrowing State. Runtime supports
status/ISR/generation and FAILED writes as well as doorbells. Quarantine rejects
new operations, but is not hardware quiescence and need not revoke an already
admitted operation. No page reclamation/reset follows from quarantine.

Planned unsafe growth for this boundary is two volatile scalar access sites in
acpi_host and one narrowly qualified Send implementation in net_device. No Send
implementation for Device, Domain, Backend or DeviceBuffer. FixedNet's private
Driver only uses retained queue scalars/barriers and the runtime lease after
handoff; its complete drop path quarantines the capability and permanently
retains published DMA and BAR/domain backing. The native masked receive callback
remains fail-stop. Guest acceptance must cover real initialized hardware, wrong
home before queue access, old authority denial, repeated handoff, terminal poison
and retained pages; hosted authority tests alone cannot accept this gate.

The first device prerequisite passes in run.z8IR1iKa after a negative control
omitting revocation failed explicitly. The focused fixture now owns its HTTPS
server/certificate/nonce; the first attempted green correctly rejected an
unrelated comparison server because the old runtime-only harness omitted server
startup. stage4-device-handoff.json retains all attempts. The ARM one-CPU network
regression passes; x86 network builds only, with no x86 SMP claim. Independent
review confirms the narrow Send/drop/lease contract. Global frame availability
before/after Drop supplements the source proof of permanent DMA retention; it
neither identifies all individual pages nor demonstrates hardware quiescence.

Before accepting the device gate, extend the same focused image with the existing
real input desktop test on CPU0 and QMP baseline/actions/final captures. An owned
test HTTPS server waits for a host-side release file written only after the guest
reports its validated input result; this finite fixture delay keeps the actual
CPU2 HTTPS exchange outstanding during real CPU0 input and display work. The
release file is test orchestration outside the guest, not a kernel transport.
Retain input/render counts inside the network interval and verify actual server
request/response plus both screenshots. No browser run or archive edits.

Final device qualification (2026-10-29): run.3hpny2Vs passes the complete focused
NIC transfer/input/display gate. Independent audit found and corrected a test
ordering gap: NETWORK_ACTIVE alone did not prove an outstanding request. The
sole QMP reader now waits for the exact authenticated fixture GET/nonce before
sending any input, records both gate transitions, and releases the response only
after the guest input result and13 exact command ACKs. The clock verifier checks
that sequence/nonce and retains the existing no-pause/no-second-RESUME rules.
Guest evidence records31 input batches,13 presentations and83716 primary dispatch
passes during the exchange. Both captures are inspected; server and guest nonce
match. The auditor independently checked the source, journal, result and PNGs.
Earlier technically passing run.DNKwOJrr is explicitly not concurrent evidence.
No new unsafe sites were required for input/display orchestration. Production
Manager/HTTP failure and decoder placement remain outside this prerequisite;
ARCH-SMP-001/003 remain open. The owned test response gate is not a performance
measurement and does not change the official Speedometer fixture/tree.

Manager integration contract before code: add a safe HTTP Engine that owns the
real Manager, a bounded Key-to-RequestId registry and one pending poll batch.
The composition root moves Engine plus FixedNet into each run_owned operation
and receives the whole owner back only on success. No borrowed Manager state is
resumed after panic. Cancellation releases the real Manager session and any
unpublished output before acknowledging the Supervisor. Normal Finish events
also prove session release before worker_finished. Publishing only moves native
Header/Body buffers; foreign descriptors remain owner-local.

Engine flush performs only bounded completion metadata/buffer ownership work
under the Supervisor lock, never Manager/TLS/device calls. A blocked data output
stays at the front with the same allocation. While any poll batch remains, no
new Manager poll or admission occurs; cancellation remains serviceable. Bounds
must account for HTTP chunk fragmentation, not assume one Body per poll: each
TLS advance yields at most MAX_INPUT plaintext bytes, and each nonempty Body
consumes at least one byte. There are at most MAX_SESSIONS active advances plus
bounded queued terminal outcomes. Retain one such batch, validate its count and
retained byte capacities, and document the conservative producer bound separately
from the Supervisor output limits. Do not coalesce/copy payload merely to fit a
smaller event count. Accepted Work also needs a retained-capacity bound, including
roots/headers/body, rather than counting just request slots.

TLS time/entropy for the owned operation use a private fixed-home capability with
fresh board wall-clock validation and architecture entropy; they do not call the
foreign scheduling-admission hook or relax native_threads_allowed. Device calls
retain their own per-CPU mask and fail-stop panic restriction. The Manager's old
blanket caller-mask comment must be replaced by the actual exclusive-owner and
concurrency-safe allocator contract; pure native HTTP/TLS calls and drops may run
outside a mask on the already-qualified shared allocator.

Engine prerequisite review (2026-10-29): four real Manager/TCP/TLS hosted tests
and six Supervisor tests pass remotely on spark-2; source policy passes. The
independent non-author audit found no blocking adapter defect. This is not a
QEMU or production-service acceptance. Pending count/bytes are checked AFTER
Manager::poll allocates its events: they bound the retained batch, not peak heap.
MAX_WORK_BYTES is16MiB per accepted request, hence up to512MiB across32 slots,
separate from Manager/TLS/output and metadata. Backpressure stops all Manager
polling, so cancel/shutdown must be handled before waiting for output capacity.
Every Engine Error, including an admission precondition failure after consuming
Submission, invalidates the entire owner; no retry with partially retained state.
Drop Engine/Manager/device outside the Supervisor lock before Supervisor::fail.

The next kernel composition adapter owns Engine and FixedNet together. Each
Manager operation consumes that complete owner into run_owned and returns it
only on success. The separate Supervisor is never captured by that closure.
Cancellation is selected under its lock, performed outside it, then acknowledged
under a fresh lock. Flush remains a bounded metadata-only operation outside the
recoverable Manager scope. The caller performs wake/scheduling only after locks
and the native operation have ended. Fixed-home time/entropy check CPU2, active
owned-operation identity and zero mask depth without invoking foreign hooks.

Worker lifetime refinement from independent review: the adapter is !Send/!Sync
once constructed on CPU2 and rechecks that home on drive/finish. It owns an Arc
of the independent Supervisor. Drop always destroys Engine/FixedNet before
Supervisor::fail, including timeout/caller teardown; construction errors obey
the same order. Successful finish consumes Worker, returns only the quiescent
FixedNet and closes the now-empty Supervisor. It cannot be reused for another
worker lifetime. The retained immutable Clock allocation is not reclaimed;
repeated construction attempts are not free and are not component restart.

Focused real Manager/output gate passes in run.oni8p8Ro after the controlled
http-output-red.5tKbrBUJ guest explicitly failed when backpressure was treated
as fatal. The actual HTTPS nonce, CPU0 delivery, one-record output budget, held
header lease, real input/display and off-stack task join pass together. The
initial run.71x3QKFl preceded lifecycle hardening and is intermediate evidence.
The probe does not require a fresh blocked transition after header extraction;
it proves bounded output plus a held delivery, not that stronger ordering.
It also polls/yields rather than demonstrating owner IPI delivery. Source audit
found no blockers. Production cancellation/panic and BrowserOwner integration
remain separate required gates; no new performance or full-stage acceptance.
The independent auditor also checked the final result/serial/server/QMP evidence
and both PNGs: Ok(Pass), no timeout, exact nonce agreement,13 ACKs within the
request/input gates, correct move/resize, and explicit guest failure in RED.
Only this Manager/output prerequisite is accepted; ARCH-SMP-001/003 stay open.

Next focused gate before code: retain the same Worker after the successful
/aluminos exchange and submit /smp-cancel from CPU0. The owned test server sends
an incomplete chunked response and keeps that connection open, so the real
Manager still owns a live session. CPU0 retains its Header Delivery; CPU2 must
observe pending output plus that live session before CPU0 cancels. Reserved
terminal delivery must proceed despite the occupied data slot. Acceptance also
checks actual Engine live/pending/active state is empty before Worker finish;
Supervisor acknowledgment alone is insufficient. A negative control omitting
Engine::cancel must fail. This is fixture-only HTTP, not a native IPC protocol.
The later panic gate will use a separate live incomplete response and require
whole-owner destruction, not recover/reuse of the quarantined device.

Cancellation prerequisite (2026-10-29): run.tNiblzuP passes after the negative
control http-cancel-red.WmnDIMeV omitted Engine cancellation while retaining
Supervisor acknowledgment. That incorrect variant fails explicitly during
output handling, without a guest timeout. The real incomplete512chunk response
has a retained RequestId and pending output while CPU0 holds the header; CPU0
receives the reserved Cancelled terminal without releasing that data slot until
worker acknowledgment. Before successful finish the Engine active/pending/live
counts must all be zero. The source auditor found no blockers. Engine::live is
its RequestId registry count, not a second independent Manager introspection;
correspondence is maintained by the reviewed accept/finish/cancel contract.
Neither peer FIN/RST receipt nor hardware DMA quiescence follows from this test.
The production panic gate and BrowserOwner integration remain required.
Independent raw-evidence review confirms cancellation-only acceptance: final
Ok(Pass), no timeout, correct completed/partial server nonce,13 input ACKs within
the QMP gate and explicit RED failure. ARCH-SMP-001/003 remain open.

Panic gate plan before code: after successful completion and cancellation, use
/smp-panic as a third authenticated incomplete chunked response. CPU0 holds its
Header Delivery; only a live Manager request with unpublished output permits
injection. Inject a Rust panic inside the SAME consumed-owner operation path;
never resume the owner. A final field witness, dropped after Engine and FixedNet,
records destruction and waits boundedly for primary and both peer CPUs to make
progress during unwind. CPU0 must observe that witness before WorkerFailed.
The failed task returns Exit42 and is joined off-stack. The network owner is
not returned after failure. The test-only FixedNet Drop observation checks that
quarantine rejects actual poll/transmit without changing queue diagnostics;
permanent DMA retention remains the reviewed Backend/Driver drop contract and
previous device gate evidence, not a new hardware quiescence claim. No unsafe
increase. Negative control drops the owner but suppresses failure accounting;
the guest must reject missing completion explicitly rather than accept a join.
Independent review strengthened this gate: ARMED plus Failed is insufficient,
since ordinary Engine errors also destroy the owner. The final-field witness
must observe the actual per-CPU native-operation panicking flag, active task,
CPU2 and mask depth0. An ordinary Err is rejected even if it destroys the same
resources. This observation is test-only and grants no recovery/scheduling API.

Focused real Manager panic gate passes in run.Ks1bFeUQ. Negative controls
explicitly reject suppressed failure accounting (HTTP failure accounting
missing) and an ordinary Err replacing panic (HTTP failed owner destruction).
The final witness observes the actual active perCPU panicking state, CPU2 and
mask0 after Engine/FixedNet fields have dropped, then witnesses new primary and
both peer CPU progress. CPU0 accepts WorkerFailed only after these witnesses;
the task returns42 and is joined off-stack. The quarantined network owner is
never returned/reused. Its Drop check rejects poll/transmit without changing
queue diagnostics; DMA lifetime follows the reviewed retained Backend, not
hardware quiescence. The former normal-path frame-availability comparison is
not used to infer failed-owner reclamation. This is a checkpoint injection with
a live real Manager and pending output, not exhaustive fault injection into all
TLS/HTTP instructions. BrowserOwner integration and full component restart are
not established. stage4-http-panic.json retains both REDs, final GREEN and the
initial negative-control build typo as a non-guest technical attempt.
Independent final raw review confirms this focused prerequisite: final Pass,
both explicit REDs, exact three-request/nonce evidence,13 ordered input ACKs,
and baseline/final PPM hashes matching the previously inspected captures.
Production BrowserOwner integration and ARCH-SMP-001/003 remain open.

Production delivery precondition before code: native completion publication must
wake the executor without consuming a foreign task slot. Add a checked source
notification that advances its release epoch and notifies the fixed owner; the
owner alone drains Supervisor into foreign captures. Observe the executor epoch
BEFORE polling sources, otherwise publication between a source check and the
post-poll epoch read can be lost. Add fallible capture adoption returning the
identical Task on capacity exhaustion, so a bounded owner pending list can retry
without copying/losing the completion lease. Existing ABI enqueue stays fatal
on failure. Accepted and active callbacks count toward capacity. No foreign
callback/destructor runs on rejection. Malformed captures/token exhaustion stay
fatal; only capacity is retryable. Native source notification carries no payload
and introduces no IPC or daemon. Focused guest will force the poll/notify race,
not depend on an incidental timer waking the owner. Any test-only unsafe sites
for authentic owned captures are budgeted here; no unsafe component ownership
or Send assertion is added.
The executor refactor reduces its lexical unsafe budget13→11 by keeping private
metadata adoption safe; public enqueue/try_enqueue retain the explicit foreign
ownership contract. Hosted capacity checks add three reviewed authentic test
capture call sites (30→33). The focused guest adds one owner-local enqueue site
using its existing owned Payload/static callbacks (9→10). No component gains
unsafe code or a new Send/Sync implementation.
Independent review corrected the focused guest phase order: existing worker panic
peer acknowledgment must finish before the new source producer waits for all64
captures; otherwise worker0 pins CPU2 while worker1 waits for worker2 on CPU2.
The first guest attempt is rejected as fixture coordination failure, not wake
protocol evidence. Production integration must also address nested callbacks:
try_enqueue alone does not guarantee progress if active callbacks occupy all
slots while nested dispatch waits for a completion. A native delivery reservation
must cover Supervisor request+data leases (32+128 at current maxima), separately
from ordinary web captures, including active callbacks. Do not claim the source
notification/try-adoption prerequisite alone solves production backpressure.

Source wake prerequisite passes in run.xJvVIL0p after corrected-fixture RED
run-1793226557336763905-2725179 explicitly reported lost publication with the old
post-poll epoch snapshot. The original64 foreign captures retain WFI/SGI checks;
one additional native source callback tests publication after a forced empty
source check, with no foreign slot used by the remote notification itself.
Hosted tests confirm capture identity/ownership returns on capacity rejection
and exact once-only execution after retry. The source is an atomic fixture flag;
production HTTP integration and native delivery reservations remain required.
The first attempt's fixture phase deadlock is retained as rejected evidence.
Independent final raw review confirms source-wake-only acceptance: corrected RED,
final Pass,64 original captures plus one source capture,13 ordered input ACKs and
recomputed transcript hashes. Production reservations/delivery remain open.

Reservation contract before code: configure an immutable native completion quota
when constructing the executor, before activation. Ordinary web captures may
own at most N-reserved slots; owner-only native completion adoption may own at
most reserved slots. Both classes share the original FIFO/timer queue; there is
no priority change, second consumer or alternate microtask loop. Counts include
queued, active and destructor-active captures and decrement only after destroy
returns. Rejection preserves the exact Task. New() retains reservation0 for all
existing consumers; production BrowserOwner will reserve Supervisor Nrequests+
Mdata slots and map one delivery lease to one native capture. No worker can
submit foreign captures through the native owner-only entry.

Focused guest before production integration: use two ordinary and two reserved
slots. A live ordinary callback with another queued ordinary callback must not
adopt a third ordinary capture, yet can receive native completion. That native
callback recursively dispatches a second native capture; a third native capture
must be rejected until one actually retires, then retry succeeds with the same
pointer. Check exact run/destruction sequence and retained active state. This
validates nested capacity accounting, not arbitrary web callback progress or
HTTP lease integration. Negative control lets ordinary captures consume reserved
capacity and must fail explicitly. Unsafe additions are limited to the public
owner-only transfer contract and the focused fixture's authentic owned callbacks.
Unsafe budget for this step: executor11→12 for the documented public owner-only
native capture transfer entry; kernel/smp_reservation_probe.rs6 sites for two
authentic callback declarations, their payload borrow/reconstruction, and two
explicit adoption scopes. No raw payload escapes or new Send/Sync assertions.
The guest additionally exercises native destructor reentry: the outer native
capture stays counted during destroy, admits one nested native callback, rejects
a second until retirement, then retries the identical capture. No mask spans
nested dispatch. This adds one authentic owner-local adoption scope to the
focused probe budget6→7; eight run/destroy outcomes are checked exactly. The
production lease acknowledgment must still be the final non-reentrant action
of its destructor before returning and releasing the executor quota.

Reservation prerequisite passes in run.nIWKVVw6 after RED ordinary quota bypass
explicitly failed. The final guest exercises both nested run and destructor
reentry with two ordinary/two native slots and eight exact capture lifetimes.
The initial callback lifetime compilation error is retained as a technical
attempt, not guest evidence. Hosted default-reservation0 executor tests remain
passing. Production BrowserOwner must still configure the32+128 reservation.

BrowserOwner delivery composition planned before code: keep the existing
Supervisor Delivery intact inside a strictly owner-local foreign capture. Build
only foreign Header descriptors on that owner, borrowing the retained native
header/body buffers during synchronous callbacks. No buffer copy, Receipt split
or weaker lease API is needed. The capture destructor first releases descriptors
and its own allocation, then acknowledges Delivery as its final non-reentrant
action; it may wake the worker after releasing Supervisor lock but may not call
foreign code or pump the executor before returning. One executor native slot
corresponds to one held Supervisor lease. Its32+128 reservation covers all such
leases. Worker notifications carry no capture, advance the source epoch, and
wake the owner after publication. The actual worker task/BrowserOwner pipeline
still requires focused guest qualification before Google/Speedometer runs.
Independent final raw review confirms reservation-only acceptance, including
8 exact run/destruction lifetimes, active destructor, RED quota failure and13
ordered QMP ACKs. Production lease integration remains open.

Production task wiring before code: BrowserOwner startup onCPU0 consumes the
initialized NIC into FixedNet and publishes one owned Rust Job in a locked
single-use slot. CPU2's dispatcher consumes it and creates/joins its native
scheduler task with its own stack/TLS; this slot is separate from personality
thread-record transfers. It is not a daemon or serialized command channel.
Requests/results remain typed owned Supervisor values. Worker wait snapshots
its release epoch before drive; submit/cancel/delivery acknowledgment update
that epoch and wake its token after releasing Supervisor. When HTTP is active
it keeps the existing finite10ms network polling bound; empty/backpressured work
can park until a native wake. Completion publication calls the owner's separate
source notification after the owned operation and all locks have ended. Failed
worker returns42 and is reaped, never restarted or handed the device again.
SMP uses this path; the single-CPU/x86 local service stays behind the same browser
service API. Shutdown must join the native worker before stopping CPU homes.
Production wiring unsafe budget: browser_http.rs5 sites (matching owned capture
run/destroy declarations, borrow/reconstruction and synchronous foreign calls),
browser_owner20→21 for reserved owner-local adoption. Worker/Channel/task handoff
remain safe Rust and gain no Send/Sync assertion. Initial Job publication and
CPU-home stop notifications advance WaitDomain CPU epochs before SGI, so an
early serviced IPI cannot be lost at WFI. Cancellation remains runnable even
when output is blocked; merely having pending input does not bypass backpressure.

Shutdown review correction before code: worker completion is not owner delivery
retirement. At the outer owner lifecycle boundary, stop service admission, request
executor quit and destroy queued captures without running their callbacks. Only
once the executor has no active callback/destructor may the owner explicitly
consume remaining Supervisor records, remove terminal IdMap entries and acknowledge
leases without invoking foreign callbacks. This works after executor quit (which
intentionally stops backend polling) and does not depend on C++ dependencies still
being usable. Teardown succeeds only with worker finished, all Supervisor entries,
queued records and held leases retired, and an empty IdMap. CPU dispatcher join
remains separately required before stopping homes. Calling teardown inside an
active callback returns incomplete; it cannot retire that callback's borrows.
The focused BrowserOwner gate admits two real service requests: one cancellation
already captured by the executor and one terminal still in Supervisor at quit.
Neither may call the uninitialized browser response consumer. A negative control
omitting source retirement must fail the bounded guest check. This adds one
unsafe fixture request-admission scope (browser_smp_probe7→8), no production unsafe.
The production queue intentionally reserves160 of1024 slots: ordinary capacity is
864, including callbacks/destructors. The earlier reservation saturation gate
checks that both quotas include active captures and preserve rejected identity.

Orderly BrowserOwner shutdown prerequisite now passes: RED
http-shutdown-red.nTMsBdQr explicitly reports retirement FAIL after native CPU2
joined0; GREEN run.wf8rHoFw retires the queued cancellation capture and remaining
source terminal, then separately joins CPU2. Existing64 owner captures and four
pthread joins remain passing. Hosted executor lifecycle assertions and Supervisor
held-data-after-terminal retirement check pass, as does architecture policy.
Source review found no new blocker for this scope. This is an outer lifecycle
operation: service shutdown and stopping/joining all foreign producers are caller
preconditions; executor retirement is a snapshot, not a prohibition on later
producer enqueue. Production fatal quarantine and real foreign response callback
delivery remain unqualified. Compact evidence: stage4-owner-http-shutdown.json.

Next focused delivery gate, before implementation: use the same production
BrowserOwner/Channel/CPU2 Worker/Manager path and immutable archive inputs, but
install authenticated Rust fixture callbacks through the existing response ABI
in the focused image only. The C++ browser consumer is not initialized there;
these callbacks cannot qualify C++ behavior. Boot nonce authenticates the actual
host HTTPS response. Verify ownerCPU0, mask depth0, status200, exact retained body,
one finish and native workerCPU2. A header callback nests owner dispatch while
its native header lease remains held; inspect header bytes again after reentry.
The ordinary producer/executor64 gate runs before this additional notification
phase. Bound failed publication with an actual owner timer capture so a missing
HTTP completion is an explicit guest failure rather than an unbounded pump.
The harness must launch/verify the existing HTTPS fixture for this focused case,
retain its request/response log and fresh clock evidence, and keep orderly
shutdown checks distinct. Native decoding and production foreign panic/fatal
quarantine are not established by this gate. Full-browser acceptance follows only
after the production ownership/failure prerequisites are actually qualified.
Independent raw review confirms the orderly-teardown prerequisite: all six
hashes for each RED/GREEN match retained remote evidence, RED is explicit failure
without timeout and GREEN is Pass with CPU2 joined0. ARCH-SMP-001/003 stay open.
Focused callback ABI fixture budget is recorded before code in
kernel/browser_http_probe.rs: three response declarations, two watchdog callback
declarations, authenticated descriptor/header slice reads and request/timer
admission scopes. No production unsafe growth. The fixture retains no pointer
beyond its synchronous callback; headers are fingerprinted before/after nested
dispatch. Shutdown requests use a distinct rejected fixture path so their possible
transport attempts cannot counterfeit the one accepted nonce response.

Real BrowserOwner HTTP delivery prerequisite passes: RED http-owner-red.pSZbhywI
omits only the production Body callback, logs an actual accepted fixture exchange
and explicitly fails callback contract. GREEN run.EXnfaKlZ accepts the matching
nonce response through CPU2 Manager and ownerCPU0 callbacks, verifies retained
headers after nested body delivery, then orderly teardown and CPU2 join0. This
uses Rust response fixtures through the existing ABI, not the C++ consumer.
The observed finish count is one; no separate late duplicate interval is claimed.
Supervisor first-terminal-wins and final retirement remain the accounting basis.
See stage4-owner-http-delivery.json. The next gate injects a real owned-operation
panic into this production task/Channel/BrowserOwner composition before any
full-browser repetition; earlier smp-foreign panic alone does not qualify it.
Independent raw audit accepts this focused delivery gate; recorded hashes match
both runs, RED has no timeout, and GREEN is Pass. It explicitly leaves production
task panic/fatal quarantine, C++ consumer and decoder acceptance open.

Production-task panic gate before code: extend the focused BrowserOwner image
with a second, incomplete authenticated HTTPS request. Its header callback keeps
its actual Delivery live while the CPU2 worker injects a Rust panic inside the
same owned Manager operation used in production. The post-field destructor
witness must observe actual native unwinding, then CPU0 owner polling and CPU1/3
dispatcher progress (real home SGIs wake parked dispatchers) before publication.
No test task substitutes for the production Channel/task. Owner receives error8
only after Engine/FixedNet destruction and preserved header bytes are reread after
nested failure delivery. Reject subsequent admission, retire leases and join42.
Previously qualified orderly-shutdown2-request evidence remains separate; this
new final phase shuts down the already failed/retired channel. Negative control
returns an ordinary error in place of panic and must fail the unwind witness.
This witnesses core progress during unwind, not component restart or C++ unwinding.
Unsafe grows only browser_http_probe9→10 for authentic second request/timer
admission. Architecture code remains unchanged; component crates remain safe.
Review correction: live/pending prerequisites are fail-stop checks BEFORE the
recoverable owned-operation boundary. An assert inside that boundary could itself
panic and satisfy the witness, falsely qualifying an inactive Manager. Apply the
same correction to the earlier smp-foreign injection. The in-flight pre-correction
run remains diagnostic; final acceptance uses the corrected source snapshot.

## Terminal publication ordering (2026-10-29)

Every HTTP worker terminal path must release-publish finished before its final
owner source notification. The owner tests finished during retirement; notifying
first permits an early wake to observe false with no later wake. A focused guest
asserts the actual final-notification boundary on the owned worker failure path
before reordering all three normal/error exits. No new unsafe or ABI is needed.

## Goal 1b follow-up qualification (2026-10-29)

The existing implementation's newly requested qualification gates now pass on
spark-3. The dedicated `smp-http-stress` profile extends the
closest real BrowserOwner callback fixture, leaving the production archives
and scheduler policy unchanged. Its one additional unsafe lexical block calls
the existing synchronous request-copy ABI with stack-owned descriptors; no
pointer is transferred to the service CPU. The callback descriptor reads retain
the existing proof and budget. No unsafe Send qualification is added.

The guest completes10,000 requests:8,971 successful bodies,997 cancellations
after live headers and32 pending requests terminated during shutdown. Exactly
10,000 terminal callbacks run on CPU0; the CPU2 worker joins exit0. The original
owned-operation panic fixture remains separate. See
[stress evidence](../tests/runtime-performance/smp/goal1b-stress.json).

The page-load matrix has ten visually accepted trials per page/configuration
(60 accepted/62 attempted). Two native4 Google loads with a failed visible logo
are explicitly rejected and retained; their low-level connection failure cause
is unresolved, so no zero-failure reliability claim is made. Native4 network/TLS
classified samples occur on CPU2, while native1 uses CPU0. Frozen ImageCodec has
no decoder thread and remains owner-local as an archive-ABI limitation.

Exact navigation also required the OS reader-retirement correction in ADR0097;
its copy at backing-store replacement is included in every final native timing.
The frozen archives remain unchanged. Final native4 Speedometer regression
control:31.02runs/min,10iterations/16suites/480steps, compared with prior30.99.
This is one control observation, not a multicore performance claim. Full
medians/p90, per-CPU attribution, rejected attempts, input rehashes and remaining
measurement limits are in the
[Goal1b comparison](../tests/runtime-performance/page-load/COMPARISON.md).

### Subsequent IRQ-driven service work (2026-10-29)

The historical matrix and control above do not qualify the current performance
candidate or prove superiority over Linux. The active comparison requires fresh
QMP-Enter/display timing, clock/profile alignment and comparable backing/cold
state; retained older samples must not be substituted for that evidence.

Native4 now configures a shared RX/TX/config MSI-X vector on CPU0 through the
original admitted Device and BAR owners, then transfers the same narrow runtime
capability to CPU2. The complete table/PBA extents and register exclusions are
checked before enabling MSI-X under MASKALL. All table writes and event mappings
are read back before removing masks. No Device or Host gains Send. Runtime
configuration stays revoked and failures retain/quarantine all backing.

The permanently installed AP handler updates counters only. Foreground dispatch
wakes the worker on a changed IRQ observation; the worker also tests its
pre-drive observation inside the wait predicate. Queue notification arming uses
the full DMA barrier and recheck; blocked output suppresses notification until
owner acknowledgment. The finite10ms fallback remains during qualification.
Native1 remains polling, so these pilots cannot establish pure SMP scaling.

The first page-load pilot confirms actual service LPI delivery on CPU2 and a
complete fixture index. It is one timing observation, not a median/p90 result or
an official Speedometer run. Detailed evidence and open gates are in
[MSI-X wake investigation](/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/investigation/msix-wake01/review.json).
