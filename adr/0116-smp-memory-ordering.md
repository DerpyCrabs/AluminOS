# ADR0116: cross-CPU exclusion and ARM translation retirement

Status: accepted for the documented ARM/KVM scope on2026-10-29 after independent
source/design review and final six-stage evidence reconciliation. See
[audit](../audits/2026-10-29-smp-final-source.md) and
[acceptance](../tests/runtime-performance/smp/ACCEPTANCE.md).
Native4=30.99, Linux4=30.20, native1=31.48runs/min; no artifact promotion.
Presentation-specific contention remains unmeasured. Owned native Rust worker
failure is isolated; arbitrary foreign/masked panic remains fail-stop. Frozen
owner-local decoder work is allowed, ADR0119 is withdrawn, and x86 remains oneCPU.

## Shared state and exclusion

Use bounded acquire/release locks initially, retaining existing allocator and
owner-index algorithms. Audit includes BootstrapHost State and reentrancy/busy
flags, Host IRQ tokens, Frames/free AVL, bootstrap heap/bitmap index, table owner
and ADR0108 journal, ADR0113 anonymous/VM ledgers and futex pins, personality
TCB/thread registry, SurfacePool/foreign leases and executor queue/activation.
Also audit panic globals, IRQ counters, console diagnostics, network/service
state, clocks and raw opaque capture owners; the list is not permission to ignore
other UnsafeCell/RefCell or unsafe Sync sites.

Local IRQ masking prevents same-CPU interrupt reentry only. IRQ tokens contain
CPU identity and a CPU-local nesting generation; restore on another CPU is
rejected. A Host token is not a cross-CPU mutex. Shared Host state receives a
separate lock and CPU-local eligibility/context admission. Locks use Acquire on
successful acquisition and Release on unlock; mutable references never escape
guards. IRQ handlers cannot acquire foreground service locks. No lock spans
context switch, wait, external callback, allocation that reenters the lock, or
ownership destruction with unknown lock dependencies.

Before implementation record the actual call graph and a noncyclic lock order.
Prefer taking registry owners out under its lock, doing mapping/frame work without
that lock, then publishing a reserved-slot outcome; reservations prevent reuse.
Mapping ownership lock serializes complete transactions; frame allocation ends
before mapping acquisition, and backing release occurs after mapping retirement.
Heap lock is innermost and cannot call Host/mapping/scheduler. Surface publication
must Release immutable completed pixels and Acquire on consumers; exclusive
writer admission also observes all retained readers. Rc/non-Send payloads cannot
be made cross-CPU by a registry lock alone; use actual transferable ownership.
Executor pop/cancel is serialized but invocation/destruction stays outside locks.

## BBM, journals and retirement

Every CPU uses the same admitted Inner Shareable Normal-WB page-table regime.
Keep the ADR0108 original-granularity/expected-word journal, actual root/descriptor
readback and poison/quarantine rules. Serialize validation, descriptor breaks,
broadcast invalidation, replacement publication and metadata commit under the
mapping owner lock. No observer obtains an intermediate mapping capability.

For a change, publish invalid descriptors, DSB ISHST, all-level, all-ASID VAAE1IS for each
covered range (or VMALLE1IS where required), DSB ISH, ISB. Publish replacement
words, DSB ISHST, complete the required broadcast invalidation and DSB ISH/ISB
before committing metadata. Use *IS variants, including negative/ancestor
translations; last-level-only invalidation is insufficient. Architectural DSB
completion is required for all participating CPUs before any backing/VA/table
reuse. An SGI acknowledgment is not a substitute for TLBI completion. AP startup
flushes its inherited translations and joins only after root/control validation;
no CPU can come online with an old root after retirement.

Application access must itself be quiescent/owned before unmap; broadcast TLBI
does not legalize a simultaneous C/Rust data race. Pinning/lease protocols prevent
reclamation while legitimate references survive. Failed publication poisons and
quarantines the owner/backing; never release it on partial cross-CPU completion.
No table-page reclamation, block splitting/promotion or permission widening.

## Proof and costs

Stage2 runs concurrent allocation/map/protect/unmap on four real CPUs. Prime
translations on every CPU before changes; demonstrate revoked access faults on
every CPU using architecture-owned recoverable test probes, including block
interiors, base-page fallback and address reuse. Check RO/RW and reader/writer
visibility, live-owner consistency and exact reclamation. Include timeout/failure
paths and lock contention/hold-time measurements. Values and independent review
are pending. Host model tests cannot prove hardware TLB completion.

No preemption, migration, x86 SMP, GPU, timer-latency work, allocator replacement
or Ladybird changes. New unsafe is confined to reviewed trusted adapters and
arch/board code with exact budgets; ordinary components forbid unsafe code.

## Initial implementation choice: frame metadata

NumericFramePool uses pinned spin0.12.3 with only mutex/spin_mutex enabled.
Its existing AVL/partition algorithm and affine FrameLease are unchanged.
Availability/allocation/release hold the same metadata mutex; no callback,
allocation, mapping or thread switch occurs inside it. Physical zeroing happens
only after the numeric lease is returned and the mutex is released. Frames and
leases acquire their Send/Sync properties structurally; no unsafe impl is added.
The trusted memory crate retains its existing deny(unsafe_code) with explicit
admission/publication exceptions; component crates retain forbid(unsafe_code).
No new unsafe is added to the frame allocator. This adds one Rust dependency,
not a rebuild or change to any Ladybird/C++ dependency archive or mlibc pin.
The lack of poisoning is explicit: internal invariant panics are not recoverable
service errors; ordinary worker-boundary panic must occur outside kernel locks.

The stage2 red guest run.kXRYmYdl boots four CPUs and passes timer/SGI, then fails
because no concurrent memory/fault evidence exists. A separate hosted four-
producer test also fails before the change because RefCell metadata cannot be
shared between threads. Its eventual pass must prove disjoint simultaneous
leases, cross-thread ownership drop, and complete coalescence, not merely a
Mutex-only test. Full mapping/Host/ledger/surface guest gate remains pending.

The focused memory image first exercises the real physical Frames owner on all
four CPUs: 256 rounds of 16 simultaneous allocations each, zero validation,
CPU/item-specific byte fills, acquire/release phase barriers, content validation
before drop, and exact availability restoration after all CPUs finish. This
subtest admits neither heap nor mappings and cannot satisfy the full stage2
verifier. The retained Frames reference is published in the existing immutable
AP boot record; no unsafe Sync assertion or numeric pointer is introduced.

Observed frame subtest: spark-3 run.K9vbUcsK, 16,384 allocations over four
CPUs, 256 rounds, exact backing restoration, 49,861,856 counter ticks at
1 GHz for the complete exercise. This includes memory initialization/checks
and barriers; it is not isolated lock overhead or a contention distribution.
The full stage2 guest verifier rejects this candidate as intended. The x86
foundation still builds in run.Muc9fU30. See the retained compact JSON records.

## Remaining authority split (source audit, not implementation acceptance)

`arch/aarch64/runtime.rs::MappingGuard` currently borrows Runtime's CPU0
Boundary, checks its IRQ vector/SPSel/controls, installs its fatal vector, then
restores that same boundary. Sharing Runtime behind a lock would still be wrong:
local IRQ context and mask restoration belong to the executing CPU. Extract an
authenticated per-CPU mapping boundary before admitting AP mapping calls; preserve
all existing control/root and restoration checks. `Active` then needs one
transaction mutex covering its table owner, Publication and owned-range arena.
`boot_store::Store` and Publication contain raw table pointers and are not
structurally Send. Any transfer implementation must prove the retained unique
arena and serialized reader/writer contract, carry an explicit unsafe budget and
review, rather than treating the mutex as proof of pointer provenance.

Existing `memory::invalidate_mapping` already uses VAAE1IS (all-ASID/all-level)
for up to16 pages and VMALLE1IS otherwise, with DSB ISHST before and DSB ISH/ISB
after. Preserve those operations; their presence alone does not admit concurrent
journal/ledger mutation or prove per-CPU access revocation. Current memory APIs
still explicitly require a sole masked PE and must not be called from APs yet.

`acpi_host::State` combines active tables, Runtime, ledgers and one MaskStack;
HostAdmission rejects contention/reentry instead of waiting. A mutex substitution
alone cannot make this per-CPU. `services/executor::Runtime` similarly has a
busy flag that terminates on competing access, and foreign captures intentionally
lack Send. Keep these services inaccessible to APs until their separate
ownership and CPU-local context contracts are implemented and tested.

## Shared mapping implementation under focused acceptance

`SharedMappings` consumes the permanent exclusive Active borrow and exposes only
owned map/protect/unmap transactions. Its explicit Sync implementation is limited
to this wrapper: no blanket Send/Sync is added to Store, Publication or Active.
A local non-Send/non-Sync context authenticates MPIDR, feature/control/root state,
and the architecture-installed IRQ vector. Each transaction masks that CPU,
checks the known state, installs the retained fatal vector, acquires the shared
owner lock, completes the existing journal/BBM/readback, then releases the lock
before restoring the verified local IRQ vector and original mask. Any mapping
error poisons the shared owner. No callback, frame allocation, wait or scheduler switch runs under that lock;
unmap returns retired backing after unlock. A map preflight rejection can drop
unpublished Pages inside map_owned_inner and therefore take the frame mutex.
Lock order is local boundary -> shared mapping/journal -> frame metadata on
that error path. Frame allocation releases its metadata lock before requesting
a mapping; no frame-locked path calls the mapper, so this edge is noncyclic.
Heap allocation is outside mapping transactions. No API returns a borrowed table reference.

The memory guest consumes Active before AP release and publishes only immutable
boot metadata. START remains closed until all CPUs acknowledge root admission;
there is no hotplug path. All map/protect/unmap activity uses the shared wrapper.
The focused workload adds256 mapped-owner cycles per CPU, with simultaneous
live owners and RO then RW transitions. This does not yet prove actual stale
translation faults. Boot stacks increase to1MiB per CPU for the bounded journal
call chain; the assembly stride is statically asserted. Unsafe budgets grow by
12 in the new architecture adapter and3 for authentic bootstrap admission.
Independent review and full stage2 evidence remain required.

The first shared-owner guest (run.M95vmAA9) completes1,024 maps,2,048 protects
and1,024 unmaps plus16,384 physical allocations with exact backing restoration;
64,070,432 counter ticks at1GHz for the entire combined workload. The full gate
still rejects absent per-CPU faults. The next focused probe uses architecture-
owned assembly derived from the existing memory-probe boundary: exact ELR/FAR,
current-EL slot/SPSel, single data abort, no Rust under temporary vectors, and
restoration/readback of VBAR/ELR/SPSR/FAR/ESR/DAIF. No arbitrary callback runs.

Each CPU publishes an authentic owned mapping address, then barriers ensure all
four CPUs prime all four views before protection/removal. RO-store rejection
and restored RW writes use only the owning CPU, avoiding a data race even if
protection incorrectly succeeds. All CPUs verify published bytes after writers
finish. After unmap, backing stays leased and no next-round map may reuse VA
until all CPUs finish probing every retired view. An unexpectedly stale read is
therefore safe to observe but fails acceptance; there are no surviving Rust byte
references. These numeric addresses are test-only observations, not service
capabilities. The service continues to accept only authentic owned mappings.

Base-page probe evidence: run.FoiVdJ0i records1,024 unmap translation faults on
each CPU (4,096 total), successful RO-store rejection and RW content visibility,
with complete backing restoration. The next candidate includes eight large
1,537-page views per CPU alongside base-page rounds; sampled offsets cover the
base, a2MiB-block interior and the exact tail page. Every sample is primed on
all CPUs before removal. Actual report deltas under the transaction lock count
large leaves, preventing mere size/alignment from being mistaken for block use.

Focused lock instrumentation reads the admitted physical counter before and
after acquisition and operation, counting transactions, acquisitions with a
failed CAS, summed/max wait ticks and summed/max hold ticks. Hold time excludes
the final metric accumulation and unlock; counter/readback instrumentation is
part of the measured workload. These are diagnostic measurements, not benchmark
speedups or a comparison with Linux. Counter frequency is recorded alongside.

Large-view/lock result: run.CaZjvDJD adds88 actual block leaves over the workload;
each CPU records1,024 base-address faults plus64 block-interior/tail faults.
All backing is restored. For4,096 instrumented transactions,3,054 acquisitions
have a failed CAS; summed wait30,436,432 ticks, summed hold20,742,480 ticks,
max wait230,896 ticks and max hold197,424 ticks at1GHz. Whole workload98,604,256
ticks. No Linux or browser comparison is implied. The full stage2 verifier
still rejects this image because the complete shared-service gate is unfinished.

A separate runner-only negative control omits both broadcast TLBI instructions
while retaining DSB/ISB, enabling the omission only after all CPUs join and just
before stress START. Invocation run-1793188314176081787-4122870 explicitly fails
the SMP workload (expected Pass, observed Fail). The earlier coarse control
omitted invalidation globally and timed out in the existing owned-view smoke
before SMP admission; that result is not attributed to the new SMP probes.
Neither mutation exists in the working tree or any promoted artifact. Exact
paths/hashes and terminal observations are in stage2-tlbi-negative.json.

## Bootstrap heap admission

The existing BootstrapHeap acquire/release lock already excludes parallel
metadata mutation. The index/bitmap reservation and release paths call neither
Host, mapper, frame allocator, user callbacks nor scheduler; the heap lock is
innermost. Preparation of Region metadata and rejection destruction occur outside
the publication lock. Growth still retains its original sole-bootstrap publisher
contract for now; this step admits consumers only, after initialization and
shared-root CPU startup publication. Counter-only IRQ handlers never allocate.
No allocator is replaced and no unsafe implementation is added.

The focused guest adds256 heap rounds per CPU concurrent with physical leases:
one varying-length byte Vec and one256-byte-aligned Vec per round (2,048 total
allocations). Every CPU retains both across the common live-owner barrier, checks
all contents and alignment, then frees them before the next round. CPU0 compares
exact used-byte accounting before START and after all CPUs publish DONE. The
full stage2 gate remains red until the other shared services are implemented.

## Native surface registry

Registry now owns its acquire/release mutex; browser-owner RefCell exclusion is
removed for this registry only. Each operation returns an owned Image or numeric
foreign WriteView, never a guard or borrowed pool/frame reference. The writer
identity is a typed generic key authenticated by the composition root: real
ThreadId in the browser, admitted fixed CPU identity in the focused guest.
This lets the guest exercise the identical registry without constructing a fake
scheduler or fake pthread. No blanket Send assertion is added; Registry is Send/
Sync only when its contents structurally permit it. The registry forbids unsafe.

Order is registry -> heap; no heap path calls the registry. Foreign painting
occurs after the registry lock releases, exclusively in the Writing interval.
finish requires that same writer identity and validates pixels before publishing
Image. Release unlock after finish and acquire before image retrieval publish
completed pixels. Retained Arc readers prevent begin_write, including readers on
other CPUs. Release may retire a handle while independent Images keep pixels.
No foreign callback or scheduler operation executes under the registry lock.

The focused guest paints four authentic registry allocations in256 rounds,
checks wrong-writer finish rejection and retained-reader write exclusion,
reads every peer's published pixels, proves stable pixel addresses on reuse,
and retains an Image across handle release. The three new unsafe occurrences
are confined to an architecture-owned pixel-writing probe; no component gains
unsafe. Browser context/Host admission still remain sole-CPU pending later work.

Surface guest red run.MzSOAuhe fails exact heap restoration: empty BTreeMaps can
retain their root allocations while the immortal test registry survives. The
corrected fixture uses an Arc-owned registry published before START; every CPU
holds an owning clone through its operations. After all DONE releases, CPU0
requires an empty registry and exactly one remaining Arc, then destroys it
outside the publication mutex. Heap accounting is compared with the baseline
before registry creation. This tests complete quiescent reclamation instead of
waiving or estimating retained metadata. Production Registry lifetime is unchanged.

Surface green run.xXUGklsp completes256 rounds on each of four CPUs, rejects
wrong writers and retained-reader writes, preserves pixel allocation identity,
and retains Images across release. Quiescent registry destruction restores heap
used bytes49,072 ->49,072, including all pool/entry metadata. Existing4,096 base
and256 interior/tail translation faults still pass. The full stage2 gate remains
red: Host tokens, shared ledgers, thread registry and executor are unfinished.

Browser build run.HblfN7Bx compiles/links the real BrowserOwner integration using
the unchanged osrasterinterface01 descriptor. Retained link inputs and their
original source files were rehashed against inputs-manifest.json. No Ladybird,
dependency or mlibc archive is rebuilt, no full browser test is run, and no
default artifact is promoted. Evidence is in stage2-surface-browser-build.json.

## CPU-local mask ownership

ARM Runtime now delegates masks to a permanently retained per-CPU Local owner.
The same adapter serves the focused APs. Admission binds a unique MP index to
actual MPIDR after authentic root/GIC/stack preparation; CPU0 terminal re-admission
requires identical affinity and no active tokens. Each operation checks actual
MPIDR. Saved DAIF and a bounded LIFO stack remain local; a token encodes its CPU
index and monotonically increasing generation. Capacity/overflow fail closed;
no stale generation is reused. Wrong-CPU/out-of-order/stale restores leave stack
and hardware untouched. A typed token remains non-Send/non-Sync. The numeric
restoration entry is unsafe and confined to the Host adapter/architecture probe.

Masking precedes stack locking. Restore pops and releases the lock before writing
DAIF; IRQ handlers never enter the stack. No heap allocation or scheduler call
occurs. The existing outer Host token table is still sole-bootstrap pending its
shared-service split, but its retained ARM tokens now enforce this actual CPU-
local contract. x86 retains its established one-CPU implementation/interface.
TPIDR_EL1 remains the existing thread TLS register, not repurposed as a CPU pointer;
current local ownership is found by authenticated MPIDR among four fixed slots.

The focused guest checks256 rounds on each CPU: two nested masks, rejection of
another CPU's live opaque ID, rejection of out-of-order and stale IDs, unchanged
DAIF/depth after rejection, and exact inner/outer restoration. The same pure
production token policy has a host test for capacity, domains and generations.

Red run.X0OQbrKU rejects CPU0 terminal admission with an active mask. The old
runtime_smoke Cleanup deliberately dropped a freshly issued restoration token
in order to leave interrupts masked. With tracked ownership that is an abandoned
interval, not successful retirement. Both architectures now expose the same
explicit mask_for_handoff operation for this bootstrap cleanup; it masks without
minting a token and grants no unmask/discard authority. Success still requires
zero outstanding tokens. A search found no other discard-of-disable pattern.

Green run.hVorA9Ib completes256 mask rounds on each real CPU; all rejected
operations preserve DAIF/depth and nested restore returns the exact incoming
mask. The targeted host policy test passes. One-vCPU input run.y64UtYiR passes
through the normal Runtime/Host path, and x86 foundation run.HLq7JwIj builds.
The outer BootstrapHost table remains sole-bootstrap until shared Host state is
split; no claim is made that the whole Host accepts parallel calls yet.

## Host mask path split

BootstrapHost no longer stores an outer MaskStack inside its CPU0 device State.
Its mask-only methods call a shared adapter that borrows no State or Runtime.
ARM delegates to the currently authenticated per-CPU Local stack; x86 provides
the same opaque-generation interface under its retained one-CPU contract.
Callback/dispatch depth checks query the current CPU's actual stack instead of
a global table. The focused guest now calls the exact Host mask adapter, not a
parallel test-only implementation. Device, firmware, clock and mapping methods
remain under their existing ownership contracts until separately split.


Host-mask integration evidence: run.hMWfYb94 passes the exact shared adapter on
all four CPUs. ARM1CPU input run.wE6tbF5I, x86 one-CPU input run.7CvNx7bT and ARM
write-text run.z3NiH7qL pass. The architecture fixture and foreign-context suites
pass; source policy passes. The IRQ-local module is also compiled in memory-
fault images, because Runtime references its type regardless of image feature.
This does not admit clock/device/ledger methods for parallel use; those remain
under their prior ownership constraints pending the native service split.

## Host allocation ledger isolation

The allocation ledger now belongs to BootstrapHost independently of its device
State, behind a dedicated acquire/release spin mutex. Reserve, heap allocation
and record form one transaction; exact-layout removal and deallocation also
share that mutex. Order is Host admission -> local mask -> allocation ledger ->
heap. The ledger guard is dropped before restoring the local mask. The first
failure diagnostic remains in CPU0 State; this change does not yet authorize
parallel calls to the entire Host allocation method or its callbacks.

The focused guest exercises the production AllocationLedger under the same
mutex with four CPUs' real byte/aligned heap allocations, rejects wrong sizes
and duplicate removals, and destroys metadata after all CPUs finish. No fabricated
addresses or pointer Send assertions are used. This is ledger/heap concurrency
coverage, not native mapping-ledger or personality admission acceptance.

Ledger checkpoint run.X5pyVB1L passes2048 real allocations, wrong-size/duplicate
rejection and zero live records; metadata destruction restores heap49072 bytes.
The combined focused exercise takes90891536 counter ticks at1GHz, including all
frame/map/surface/mask probes; this is not an isolated ledger-lock benchmark.
ARM1CPU input run.qtYtBZTq and x861CPU input run.oLcc2fmj pass the real Host path.
Compact evidence: tests/runtime-performance/smp/stage2-allocation-ledger.json.

## Production mapping-owner integration (in progress)

ARM BootstrapHost consumes Active into the same SharedMappings used by the
four-CPU stress image. Owned map/protect/unmap, permanent MMIO extensions and
presentation must all serialize through that owner; no separate display/table
borrow survives construction. Runtime admits a local mapping capability from
its authenticated IRQ vector, without lending mutable Runtime to the shared
owner. CPU0 device admission remains in force while personality state is split.
x86 keeps the original sole-CPU Active path under the same Host interface.
Presentation initially holds the same lock and local mask for its duration;
this conservative contention cost must be measured before browser acceptance.
Unsafe additions are confined to architecture admission/extension and the
existing Host ownership-transfer constructor, with explicit budget entries.

Integration checkpoint: ARM input run.0CcbTANF exercises the shared MMIO/display
owner and passes rendered input checks; x86 input run.EPQBdjGp passes its unchanged
sole-CPU path. Native owner-ledger run.rh2sFCea passes64 live anon owners and32 VM
views, including pins, exact releases and RO/RW transitions, using the unchanged
candidate archives without entering Ladybird. Four-CPU shared stress run.hzRPZ97g
retains4096 transactions,3065 contended acquisitions,34890848 wait ticks and
22764880 hold ticks at1GHz; max wait231136 and max hold198640 ticks. These focused
mapping measurements do not measure presentation contention or browser speed.
Evidence: tests/runtime-performance/smp/stage2-host-mapping.json. All normal
Host/personality entry remains sole-CPU until its separate admission is changed.

## Independent current-CPU mapping admission

The architecture local registry records the installed IRQ vector together with
MPIDR at the existing unsafe CPU admission boundary. Its checked reader rejects
a changed vector or foreign CPU. SharedMappings admits a non-Send local context
from that registry and verifies the full retained translation controls; callers
no longer supply a raw vector or assert that it is authentic. Runtime and the
four-CPU stress image use this identical safe entry. Re-admission remains an
exclusive, quiescent architecture handoff with no active masks or live local
mapping contexts. This prepares shared services to run without a CPU0 Runtime
borrow; it does not itself relax Host/personality's remaining sole-CPU contracts.

The read-only ARM CounterReader is now structurally Send+Sync: it contains only
TickScale, not timer interrupt ownership. Each read requires an admitted current
CPU and an unchanged CNTFRQ matching the capability. Admission records the
physical counter frequency along with the IRQ vector; the unsafe admission
contract requires permitted counter access and a stable shared epoch. Timer
arm/cancel remains affine and per-CPU. The focused guest transfers one CPU0 reader
to all four CPUs and checks monotonic readings against all peer timestamps after
an acquire/release barrier. This clock service change does not remove the older
Host device-admission gate or authorize parallel personality entry by itself.

Current-CPU admission evidence: run.jSuHxSkN (four CPUs), run.Ve8x2DGz (native
owner-ledger). Shared-clock evidence: run.KrNVA7Ks checks256 rounds on each of
four CPUs using one CPU0-created reader, at1GHz, with peer timestamp ordering;
run.jOh7iajR passes the actual native owner-ledger path. Combined focused stress
takes97712880 ticks, including heap/mappings/surfaces/masks and counter checks;
this is not an isolated clock-cost measurement. Full stage2 admission remains
incomplete. Compact evidence: stage2-current-admission-clock.json.

## Mapping service outside device State

HostMappings moves out of the mutable device State. Mapping calls no longer
borrow Runtime: ARM uses current-CPU admission and its checked read-only counter;
x86 captures an affine immutable mapping boundary during construction and retains
RefCell exclusion under its explicit sole-CPU contract. No device/timer programming
owner is duplicated. All permanent MMIO resource checks stay in device State and
lend only the separate mapping service for publication. The existing Host entry
checks remain until callback/health admission is split; this ownership step alone
does not authorize all Host callbacks on APs. Unsafe additions are restricted to
the x86 architecture facade's existing verified mapping primitives (ADR0116).

Detached-owner evidence: native owner-ledger run.CV5VsKjA, ARM input run.tMgUxKDa,
x86 input run.ho3PB8iK and x86 CXX run.QZ3kSfLe pass. Four-CPU run.S3UjLD5E uses
production HostMappings directly, with per-operation current-CPU admission:
4096 transactions,3067 contended acquisitions,32341616 wait ticks,23017312 hold
ticks, max wait228912/max hold197520 at1GHz. All four CPUs observe1024 revoked-base
and64 retired interior/tail faults. Combined focused exercise85818352 ticks;
no browser speed claim. See stage2-detached-mapping.json. The enclosing Host
State/callback admission and diagnostic paths remain separate pending work.

## Shared Host service admission

Owned mappings and the immutable ARM counter no longer borrow device State.
The current CPU index comes from architecture admission. CPU0 still rejects
reentrant State access (and mapping calls from its deferred callbacks); another
admitted CPU may use shared mappings/counter while CPU0 owns device State or
executes a callback. Sticky poison is atomic and applies to every CPU; a later
device transaction observes poison set by a shared mapping failure. Device
methods and personality foreground admission retain their existing sole-CPU
contracts. Browser diagnostic console access already has acquire/release
exclusion and drops a contended message; this is best-effort diagnostics, not
worker termination evidence or an accepted stage4 panic protocol.

Shared admission evidence: run.4cAiigMg checks256 rounds per CPU against CPU0
State ownership and callback publication, then global poison. ARM owner-ledger
run.5ddSLj68 and x86 CXX run.cwNUH7W6 pass the changed Host methods. Six foreign-
context policy tests pass on spark-2. Evidence: stage2-shared-host-admission.json.
This verifies the shared admission policy alongside real concurrent mapping
service tests; it does not claim an end-to-end AP personality/browser entry yet.

## Shared Host heap service

HostHeap owns allocation metadata and the first-failure snapshot together under
one mutex, independently of device State. Its order is local mask -> metadata ->
bootstrap heap; all guards end before restoring the CPU-local mask. Allocation,
exact free and diagnostics borrow no Runtime. Host checks CPU0 IRQ callback
admission before entering this service; APs use authenticated shared health.
The focused guest exercises this production service with real foreign buffers,
including zero-size allocation,16-byte alignment, retained contents and exact
retirement; the architecture probe alone dereferences returned foreign pointers.

HostHeap evidence: run.WDdSF5vz passes1024 concurrent allocations and restores
heap49072 bytes exactly after all buffers and metadata are retired. Per-CPU timed
run.ZwA6Ro4G:2513712/2512064/2511568/2512832 ticks at1GHz for256 rounds each. These
intervals include barriers, content checks and deliberately failed Layout requests;
they are not isolated lock latency. First-failure snapshots remain unchanged under
all four producers. ARM owner-ledger run.YqlSgU0F and x86 CXX run.stSeGQEA pass
real Host paths. Evidence: tests/runtime-performance/smp/stage2-host-heap.json.
CPU0 releases its device admission after checking IRQ depth and before entering
HostHeap; cooperative/no-callback/no-preemption execution keeps that local check
valid. AP allocation/free never borrows CPU0 State. Snapshot reads acquire only
metadata and never allocate, invoke callbacks or reenter the heap service.

## Native filesystem ownership prerequisite

Personality Runtime currently combines memory/VM ledgers with file capabilities;
its backend's Rc<RefCell<FileStore>> prevents cross-CPU ownership. File ownership
therefore changes to Arc<Mutex<FileStore>> independently of scheduler/wait-token
state. Bootstrap import still requires Arc::get_mut, rejecting live capabilities;
normal file operations hold the mutex only for bounded filesystem work and release
it before mapping publication, callbacks or switching. File population may allocate
frames/heap under this lock; neither allocator calls back into the file store.
No blanket Send/Sync assertion is added. The four-CPU focused image instantiates
the exact SharedFiles/FileStore and checks concurrent append integrity, metadata
visibility and quiescent Arc destruction without linking C++ archives.

Filesystem checkpoint run.AR9jNbRl passes1024 concurrent appends with8192 bytes,
unique intact records, barrier-visible metadata and quiescent owner destruction.
Per-CPU intervals623440/622672/621792/623360 ticks at1GHz include append, metadata
and barriers, not isolated mutex cost. Fifteen backend tests pass, including
resource import rejection while a real Arc capability exists. Native ARM
owner-ledger run.2hcPFGhL and x86 CXX run.co2foKo2 pass. Compact evidence:
tests/runtime-performance/smp/stage2-native-files.json. Personality memory/VM
ledgers and wait/scheduler ownership remain incomplete; full stage2 stays red.

## Native memory-owner transfer

NativeMapping/NativePages stop caching a second raw pointer: base() projects the
address from the retained OwnedMapping/Pages capability without borrowing its
bytes. Pages exposes its authenticated backing address as a numeric projection,
not a new owner or slice. Native memory owners consequently derive Send from
their real fields; no unsafe Send/Sync implementation or integer-only replacement
for ownership is introduced. NativePages destruction still requires authentic
current-stack admission; Send is not permission to fake that admission.
The focused test transfers the production NativeMapping through a synchronized
owner slot after every CPU has stopped accessing the view; a neighboring CPU
performs unmap and retains backing until all CPUs observe translation faults.

Owner-transfer evidence: run.oNc3zDSO moves1024 actual production NativeMapping
values to a neighbor for unmap; each CPU still records1024 retired-base faults
and64 interior/tail faults, with physical backing restored. The synchronized
slot is a focused ownership-transfer probe, not a serialized IPC transport.
Native ARM owner-ledger run.T7GqD6Dx and x86 CXX run.AQOR4b5n pass address
projections and native allocation/release. Both production owner types satisfy
compile-time Send bounds from their real fields, without unsafe marker impls.
Evidence: tests/runtime-performance/smp/stage2-native-owner-transfer.json.
The complete shared-service gate stays red until the actual Runtime ledgers,
thread registry and executor synchronization are implemented and exercised.

## Personality memory/VM ledger lock

Runtime separates its anonymous and VM owner ledgers from descriptor/lifecycle
State into one acquire/release mutex. Every allocate/free/map/protect/unmap and
combined futex pin transaction uses that mutex. The local mask precedes the
mutex; guards end before mask restoration and before compare_park. Both pin
checks and rollback are one transaction, and both post-wait unpins share one
transaction. File-backed mmap holds memory metadata, then briefly descriptor
State and the native file store while creating the owner; no State path acquires
the memory lock in the reverse order. Native publication/destruction is bounded
and non-scheduling under the existing NativeServices contract. The remaining
Runtime State admission is still sole-CPU and must be replaced separately; this
step does not claim concurrent entry to the whole personality runtime.

The same pin scope now surrounds futex wake as well as wait. Previously wake
relied on non-scheduling sole-CPU execution; that does not protect its referenced
AtomicI32 from another CPU retiring the mapping. Both operations now pin tracked
anonymous/VM ranges before constructing the atomic reference, release the metadata
lock for the backend call, and unpin both tables even when the call returns an
error. Unknown (stack/static) ranges retain the caller's lifetime obligation.
Native owner-ledger checks wake on both tracked kinds and then exact retirement.

## Personality TCB identity registry

The finite TCB address-to-TaskId table now has its own acquire/release mutex,
independent of descriptor/lifecycle State. Insert atomically checks both address
and task uniqueness; lookups copy only TaskId; remove publishes absence before
unlock. No reference, callback, allocation or task switch crosses the lock.
Runtime masks local IRQs before registry entry and restores them after unlock.
The registry owns identities only: callers still guarantee authentic live TCBs,
stop the task and quiesce name queries before unregistering/reusing an address.
A lock cannot replace that lifetime contract. Full Runtime admission remains
sole-CPU pending the scheduler/backend changes. Focused AP tests use numerical
identities without dereferencing them and exercise the exact production table.

Four-CPU run.1AoZ4Hhf verifies1024 registrations, cross-CPU lookup/removal,
uniqueness, capacity and empty retirement. The256-round intervals are1196592,
1195744,1196224,1196416 ticks at1GHz, including barriers/checks rather than isolated
lock overhead. ARM native owner-ledger run.TxnFxi45, x86 CXX run.dun5UWQu and25
runtime host tests pass. See stage2-tcb-registry.json. Full stage2 remains red.

## Executor metadata and capture transfer

The executor's checked busy flag is not a cross-CPU lock: simultaneous producers
currently terminate. Replace that metadata exclusion with an acquire/release
mutex, taken after the local IRQ mask. Queue mutations, outstanding-count and
nested-dispatch depth share one transaction. Release the lock and local mask
before notify, poll, wait, run or destroy. Only the fixed owner consumes entries
and invokes foreign callbacks. Existing token order, capacity including active
callbacks, timer eligibility, cancellation and deferred quit retirement remain.

Task's raw C triple remains neither Send nor Sync. The specialized Runtime Sync
contract protects only opaque queue metadata; it never grants a producer access
to another capture's payload. Unsafe enqueue requires exclusive transfer to the
fixed owner, with payload/dependencies safe for that crossing. Owner-local GC
captures stay on their owner. Foreign workers must obey the existing browser-v1.h
contract: owned captures, no later producer access, no JS/GC/non-atomic AK access.
CoreLoop's wake capture is uniquely allocated, with atomic wake coalescing;
CoreLoop deferred_invoke moves its Function; EventLoop GC and ImageCodec capture
creation explicitly assert owner. These are interface-side source observations,
not proof of every pinned archive call site; cross-CPU browser activation still
requires the remaining producer/lifetime audit in stage4. No archives change.

The host test backend now models per-thread IRQ masks instead of an accidental
global mutex. Four producers enqueue together for1024 rounds; only the owner runs
and destroys4096 captures, outside the local mask. The sole unsafe-budget increase
is one test invocation of the existing enqueue adapter with uniquely boxed,
transfer-safe payloads (services/executor/tests/owner.rs:29 ->30). No production
unsafe growth is required for metadata synchronization. Focused ARM evidence must
also exercise the production queue on real secondary CPUs; IPI wait remains a
stage3/4 acceptance item, not simulated by this metadata test.

The focused ARM executor driver has six unsafe sites (budget6): the native
backend contract, two fixed C callbacks and their authentic boxed payload
access/retirement, and enqueue's unique Send Capture transfer. All architecture
admission is in arch/aarch64. It uses real per-CPU masks and CPU0-only consumption,
with no parking emulation: unexpected wait fails. The immortal executor itself
is reserved before the heap baseline; all1024 capture allocations must retire
back to that baseline. This test does not claim cross-CPU IPI wake acceptance.

Executor evidence: stage2-executor-metadata.json. With only per-thread host masks,
the old busy implementation exits73 on simultaneous producers. The corresponding
ARM guest run.20zEhwYr ends explicitly with frame stress timeout (not a passing
subtest). With the mutex, run.D2mlIZZo retires1024 captures on CPU0; each producer's
run/destroy sequence is exact. Intervals1668512/1668496/1668784/1669024 ticks at1GHz
include barriers, heap work and callback assertions. Immortal executor storage
adds448 bytes before the baseline; all capture allocations return heap49520 to
49520. Eleven executor tests, nine compatibility tests and x86 freestanding check
pass. ARM owner-ledger run.zH7Hfmfn links the unchanged browser candidate and
passes. Full stage2 and remote-owner wait/IPI acceptance remain outstanding.

## Backend wait identities and task names

WaitRegistry tokens become Arc<WaitToken>; the token itself is an immutable,
atomically assigned scheduler identity. A mutex serializes address lookup,
waiter-count acquisition/release and slot reuse. Each waiter/waker retains its
own Arc after unlocking, so reuse cannot alias a still-retained old identity.
The bounded native task-name/foreign-entry table receives a separate mutex.
Local IRQ masks precede both locks; no scheduler wait/wake/yield/exit is called
while holding either lock. Task name copying finishes before unlock; no borrowed
entry escapes. No new unsafe sites or Send/Sync assertions are required.

This does not fix the scheduler's compare/register/park race across CPUs. The
backend stays under its sole-CPU admission until stage3 supplies the actual
cross-CPU protocol. The focused stage2 exercise checks token identity lifetime
and reclamation, never pretends a token-reference test is a lost-wakeup test.

Evidence: stage2-wait-identities.json. The pre-change compile-time Send requirement
rejects Rc<WaitToken> (this is not a guest behavioral red). Sixteen backend tests
pass after Arc/mutex conversion. Four-CPU run.Pvlg36O8 performs2048 acquisitions,
checks shared current identity, preserves distinct retained stale identities on
address reuse and retires every owner. Heap49520 restores exactly. Per-CPU256-round
intervals2433744/2433696/2433632/2433664 ticks at1GHz include six barriers per round
and Arc allocation/retirement, not isolated mutex latency. ARM owner-ledger
run.sMNovMB0 and x86 CXX run.mwrIErgX pass native backend regressions. Neither this
probe nor the compile check claims a cross-CPU park/wake result.

## Personality State exclusion and local reentry

Descriptor/lifecycle/cwd/browser metadata receives a mutex. Its reentry check is
separate: a bounded64-CPU atomic bitset records which CPUs are inside a State
transaction. A competing CPU may wait on the mutex; the same CPU must fail before
trying to lock recursively. The non-Send guard clears only its own bit. Acquire
order is authenticated context, local IRQ mask, local reentry guard, State mutex;
release order is mutex, reentry guard, local mask. No guard crosses a switch or
foreign callback. Memory-to-State nesting used for file mmap remains allowed;
no reverse State-to-memory path is introduced.

NativeServices exposes the authenticated current CPU slot, with a sole-CPU
slot0 default for existing backends. Kernel backend uses the architecture's
already admitted current_cpu_index. A CPU slot never grants admission: the
existing backend context predicate is still checked and currently rejects AP
personality entry. Resource Send/lifetime and scheduler contracts remain separate
requirements. No production unsafe growth is required; State's UnsafeCell is
removed. A focused four-CPU probe tests the identical admission guard, peer
independence, same-CPU rejection and restoration; full Runtime concurrency still
requires direct memory/VM-ledger evidence.

Evidence: stage2-personality-admission.json. The legacy global-guard extraction
run.sbeqZlq5 fails the four-CPU gate; bitset run.D9m4LjZN passes256 rounds per CPU,
peer independence, reentry/invalid-slot rejection and restoration.25 runtime
and16 backend host tests pass, including original fatal C-boundary reentry.
ARM owner-ledger run.8lTfU3fE and x86 CXX run.X4ZJFCsU pass. The focused guest
exercises the admission primitive; it does not authorize whole Runtime AP entry.

## Direct personality owner-ledger stress

The focused image will instantiate the actual libc Runtime with a memory-only
native backend: authentic Frames, HostMappings, NativeMapping and per-CPU masks.
Unsupported file/scheduler/clock/entropy operations fail explicitly; no fabricated
thread or wait success is supplied. Mismatch compare is checked against the real
AtomicI32; wake returns Unsupported, testing pin cleanup on error. This does not
activate the production browser backend on APs.

NativeServices may admit several CPUs only when its shared state is synchronized
and every owned resource supports transfer between those admitted CPUs. Its
unsafe contract carries that obligation; existing sole-CPU implementations keep
their predicates. The focused page owner is structurally Send and retains a real
zeroed Frames lease; NativeMapping is the existing production owner. Runtime
startup vectors and the unused allocator bridge are authentic immortal storage.

Four CPUs concurrently use actual Runtime anonymous allocation/free and VM
map/protect/unmap, mismatch futex and wake-error pin cleanup. Neighbors retire
owners after all accesses quiesce. Revoked VM backing remains retained until all
CPUs fault, then is released before reuse. Concurrent umask transactions also
exercise the real State mutex (exactly one initial-zero observation). Permanent
focused Runtime/backend storage is reserved before the heap baseline; every
submitted anonymous/view owner must restore physical/heap availability.

The focused architecture driver has budget12 unsafe sites: the PageLease and
NativeServices contracts, two terminal unused C allocator bridges, authentic
Runtime construction, six groups of C-memory/protection/pin/retirement calls,
and the all-CPU revoked-access probe. It introduces no unsafe component code and
no raw-pointer Send assertion. The backend's current CPU is authenticated by
irq_local; unsupported task identity/scheduling is terminal instead of invented.

The complete stage2 verifier retains its original primary owner-loop counts and
additionally requires each exact service marker once: personality ledgers/State,
per-CPU reentry, wait identities, TCB identities, executor, file store, surfaces
and IRQ masks. Canonical CPU summaries describe the primary loop; the separate
personality loop contributes another1024 maps/unmaps and2048 protects. Final
markers are emitted only after all per-CPU completion, fault and reclamation
checks. The existing red observations are retained; the verifier is strengthened,
not relaxed to accept partial TEST PASS output. Scheduler/IPI and production
foreign AP admission remain stages3/4; independent ADR/milestone review remains
required before design acceptance.

Complete focused gate: run.JqrsjHFa on spark-3 returns Pass through the strengthened
smp-memory verifier. stage2-complete-gate.json retains all marker/configuration/
artifact/source hashes and references the earlier stage red and TLBI-negative
controls. The first direct Runtime probe run.TBm6yvFO passed1024 anonymous owners,
1024 VM owners,2048 protects and1024 revoked faults on every CPU; its per-CPU
256-round intervals were27505088/27505408/27505808/27505088 ticks at1GHz including
all operations/barriers. Physical availability restores, and heap58464 restores
exactly. Shared table transactions total8192 across primary and Runtime loops.
The complete-gate record contains the final run's independent measurements.
Twenty-five runtime,16 backend and2 verifier host tests pass. Stage2's technical
guest gate is green; this draft and its unsafe design still await independent
review. No production foreign AP or scheduler wake acceptance follows from it.

## Topology-sized admission correction (2026-10-29)

Production CPU-local storage must distinguish a representational ceiling from
online CPUs. IRQ token CPU tags support256 indices; the current WaitDomain wake
mask supports64, so the shared implementation ceiling is64 logical CPUs. Actual
admission is the authenticated, dense Limine/ACPI CPU list, with BSP normalized
to index0. Unsupported GIC SGI affinities remain explicit admission failures;
capacity64 alone does not prove routing support for every MPIDR layout.

Large boot stacks and exception stacks are owned frame leases allocated only
for present CPUs and retained before AP release. Their bounds are published
before the Limine release handshake; stackless entry acquires the selected top.
Per-CPU ready/work/stop loops range over the admitted count, never unused capacity.
CPU membership stays frozen during table publication/retirement. Broadcast IS
TLBI plus DSB ISH completes in the same shareability domain for every admitted
walker; increasing capacity must not replace that protocol with local invalidation
or infer completion merely from a count of slots. No CPU hotplug is introduced.

Discovered-topology retirement supplement: after all generic runtime tasks have
joined and no task can map/reuse VA, CPU0 owns a live read-only guarded view.
A release-published phase lets every admitted dispatcher prime a translation;
all acknowledge only after the finite architecture probe returns. CPU0 then
unmaps using the real Host and retains returned Pages. A second phase requires
a translation fault on every CPU before backing retirement or any next mapping.
Only the architecture test owns address publication; no caller-supplied raw
address API is added. Reuse is frozen for the whole phase, AP hooks perform no
other mappings, and the temporary probe vectors restore IRQ state before Rust
resumes. Counts/membership use actual immutable topology. One unsafe probe call
site is explicitly budgeted in arch/aarch64/smp_retirement.rs (ADR0116).

## Consolidated measurement disposition (2026-10-29)

The earlier implementation checkpoints are historical. The complete stage2
record (`stage2-complete-gate.json`, GREEN run.JqrsjHFa) supplies the following
measurements at a 1 GHz counter frequency. Intervals include the actual test
work and barriers; they are not isolated lock costs or browser speed claims.

| Shared service | Exclusion/publication | Retained measurement and limit |
|---|---|---|
| Frame allocator | Acquire/release metadata mutex; leases leave the guard | 16,384 allocations in the combined 172,810,160 ns owner workload; allocation-only checkpoint also retained. No isolated final-frame-lock histogram. |
| Mapping owner and BBM journal | One acquire/release transaction lock; broadcast TLBI completion before retirement | 8,192 transactions, 3,068 contended; summed wait 30,574,240 ns, hold 33,943,664 ns; maximum wait 229,600 ns, hold 199,040 ns. These are mapping stress measurements. |
| Anonymous/VM ledgers and pins | Personality state mutex and reservation/owned-release rules | 256 rounds per CPU; intervals 21,654,720–21,654,864 ns, including mapping work and barriers. |
| Bootstrap heap | Existing acquire/release heap lock, innermost | 2,048 allocations, exact 58,464-byte baseline restoration. Host heap service 256-round intervals 1,560,016–1,560,912 ns; no isolated bootstrap-lock cost. |
| SurfacePool leases | Registry mutex, exclusive writer and retained Arc reader protocol | 256 rounds per CPU; wrong writer/retained reader rejection, pixel reuse and release lifetime. Included in combined workload only; independent surface/presentation contention timing remains open. |
| Personality thread registry | Registry metadata mutex; authentic per-thread TLS/identity | 256-round intervals 859,584–859,920 ns, including barriers and checks. |
| Executor metadata | Queue mutex; owner-only run/destruction outside guard | 1,024 captures; 256-round intervals 1,147,472–1,147,888 ns, including barriers and capture lifecycle. Real owner IPI tests are separate stage4 evidence. |

This table does not close presentation-contention measurement or independent
soundness review. The topology retirement supplement checks a primed address
on every CPU before/after unmap; it is not a replacement for concurrent mapping
stress or the earlier deliberate TLBI-negative experiment.

## Presentation cost limitation (2026-10-29)

ARCH-FINAL-002 is retained explicitly: presentation holds the shared mapping
lock and its separate wait/hold cost is not measured. Existing mapping stress
and per-service measurements above remain valid within their stated scopes;
whole-browser profiles do not isolate this cost. A proposed extra fixture was
not implemented, and its temporary verifier was removed. Do not describe the
serialization point as eliminated or its presentation cost as quantified. This
is a disclosed performance limitation, not a newly discovered memory-safety
failure or a requirement to alter the frozen browser/renderer.

## x86 Goal 1c protocol foundation (2026-10-30; not guest acceptance)

The safe numeric reconciler in `arch/x86_64/smp_topology.rs` requires exact
agreement between enabled MADT processors and retained Limine MP descriptors,
including both ACPI UID and full APIC ID. BSP becomes logical CPU0; sparse and
x2APIC IDs are preserved. Disabled online-capable processors are not hotplugged.
The reconciler alone grants no secondary admission. The terminal stage1 handoff
is now documented in ADR0115; the normal one-CPU runtime contract is unchanged.

`arch/x86_64/shootdown.rs` implements a testable serialized epoch/acknowledgement
protocol. At this foundation checkpoint its hardware adapter was pending;
the completed backend is documented below. Its integration uses one
SharedMappings owner with two architecture backends: ARM broadcast TLBI and x86
IPI retirement. No second x86 table owner may be introduced. In the ADR0108
transaction, break descriptors before Release-publishing a new checked epoch.
Every CPU that may cache the shared root participates, including the initiator.
Each destination Acquire-loads that epoch, completes whole-context architectural
invalidation, then Release-publishes its matching acknowledgement. The owner
Acquire-observes every acknowledgement before make/metadata commit, returning
backing or reusing VA/table storage. Where make needs a second invalidation, it
requires another completed epoch. Delayed/coalesced IPIs cannot acknowledge a
future epoch. Epoch overflow, overlapping transactions and bounded-wait expiry
are terminal; serialization and backing remain retained on failure.

The adapter must invalidate global translations too if the admitted root permits
them; an ordinary CR3 reload cannot silently stand in for that contract. It must
also solve mapping-lock progress explicitly: a remote CPU spinning on that lock
with IF=0 cannot be required to take a maskable shootdown IPI. Neither the handler
nor its completion path may acquire the mapping lock, allocate, dispatch or enter
foreign code. Do not enable SMP mapping mutation before this progress property
and actual fault-on-every-CPU gate are demonstrated.

Ordering review rule: the Release epoch publishes descriptor writes; each
Release ACK publishes completed invalidation; the corresponding Acquire loads
are mandatory even on x86 TSO. Local IRQ masking grants no peer exclusion.
The model tests run the same production protocol with forced delivery ordering,
missing ACKs, stale epochs, and an ACK-without-invalidation negative backend.
The last case deliberately passes the ACK protocol but fails the translation
oracle, demonstrating why host protocol tests cannot certify guest shootdown.

For Goal1c, the reviewed four-vCPU TCG launch must explicitly select single-thread
round-robin execution on spark-2, with pinned deadline-capable QEMU identity.
That launch contract is not enabled by this checkpoint. Round-robin execution
checks protocol correctness, not simultaneous x86 execution. Force vCPU switches
at publication, invalidation and acknowledgement points using reviewed icount
settings or deliberate test yields; retain failing runs. ARM/KVM exercises the
same shared locking/wait code concurrently. Performance on x86 is out of scope.

**x86 concurrency under KVM is unverified.** A future x86-hardware KVM run must
show four simultaneously runnable CPUs with reconciled topology, independent
LAPIC/deadline/IST state, real IPI delivery, concurrent map/protect/unmap with
revoked-access faults on every primed CPU and a skipped-shootdown negative,
one million cross-CPU wakes without losses, HLT/IPI idle-race coverage, fixed-home
personality/executor ownership and worker-panic progress, plus the preserved
browser desktop/HTTPS closure. Both xAPIC and x2APIC modes require coverage;
TCG results cannot supply that claim.

## x86 shared owner and NMI-delivery IPI backend (2026-10-30)

This supersedes the hardware-pending statement in the foundation checkpoint.
Both architecture facades consume the same `kernel/src/shared_mappings.rs`
owner: one retained table/journal value, Acquire/Release serialization, sticky
poison, and an unsafe native transaction boundary. No references to the mutable
owner escape it. The extraction changes no ARM privileged entry or TLBI sequence;
ARM/KVM's full memory gate remains green (`run.KmFBsTl3`). The x86 facade
acquires its own CPU's mask and fatal/NMI IDT before waiting for the common lock.
It never borrows CPU0's token, GDT, TSS or vectors on an AP.

The x86 backend uses LAPIC **NMI delivery mode** IPIs. A maskable vector would
not make progress when a peer is spinning on the mapping lock with IF=0. NMI
entry is finite assembly on the receiving CPU's private IST1, with GS retained
as CPU-local storage and FS untouched. No Rust, lock, allocation, dispatch,
callback or LAPIC EOI occurs in this handler. This focused q35 admission reserves
NMI delivery for shootdown; it does not admit an NMI watchdog or another NMI
service. It verifies the retained root and rejects CR4.PGE/PCIDE before each
whole-context CR3 reload. A future global-page or PCID contract must replace the
backend; plain CR3 reload is insufficient for either extension.

The one owner first verifies the expected leaves including hardware A/D bits,
breaks them to absent, publishes a checked mailbox epoch with Release, flushes
locally, and sends IPIs to all other admitted root holders. Each handler loads
its request with architectural acquire ordering, reloads CR3, completes MFENCE,
and publishes the matching ACK with release ordering. The initiating safe
protocol Acquire-observes all ACKs before make. Nonzero replacement leaves get
a second completed epoch. Readback and metadata commit precede the return of
backing. Failed descriptor publication also retires possible stale translations;
an error poisons the owner. An ACK timeout (five seconds or the finite poll
ceiling), unsupported root/control state, or epoch overflow parks fatally while
retaining the transaction, tables and backing. No failed shootdown frees pages.

Ordering review requirement: keep Acquire/Release on owner, admission, request,
ACK and wait-domain publication, despite x86 TSO. Aligned assembly mailbox loads
and stores carry LFENCE/MFENCE as documented beside the entry. Relaxed diagnostic
counters never grant ownership or serve as readiness flags. The tests deliberately
hold the first real mapping owner until another vCPU contends with IF=0; NMIs
must complete inside that actual lock wait. This is an explicit known-point TCG
interleaving, not simultaneous execution and not an icount claim (the pinned
QEMU rejects icount).

The masked all-home initiation gate passes; the genuine skipped-shootdown image
also passes its negative verifier (`run.qIZvszpq`): CPU2 ACKs without CR3 reload,
retains the primed translation and reads retired backing, while the other homes
fault. Backing is intentionally retained even after the negative oracle. The full256-round positive gate is GREEN in `run.LbsfsAFk`: all four CPUs
fault after unmap on every primed peer VA and reject RO writes; exact backing
availability is restored. The one owner records4096 transactions,3072 contended
acquisitions and10752 NMI completions during actual masked mapping-lock waits.
The initial600s timeout and diagnostic replay remain retained; the positive
uses an explicit1800s bound. Reproduction and archive locations are tracked in
`tests/runtime-performance/smp/x86/README.md`. This closes the TCG stage2 protocol
gate, with no x86 KVM concurrency claim. A later fixture review also removes an
unnecessary dependency on FIRST_OWNER publication before a waiter records its
arrival; a real waiter may arrive earlier on simultaneous hardware. No mapping
or shootdown implementation changes in that correction.


The final common-owner memory gate also passes in `run.dg3qotNi`; production
retained-Host retirement passes in `run.ErHU3EUb`, and the four-CPU preserved
Browser/pthread/panic closure passes in `run.SAUljzXS`. ARM/KVM's neutral service
adapter regression passes in `run.tXyt2yml`, including actual device IRQs, HTTPS
and peer progress during owned unwind. These extend protocol coverage; the
unverified x86 KVM concurrency and x2APIC runtime limitations above remain.

## x86 incremental owner and stable A/D values

Desktop regression sampling found repeated whole-tree inspections dominating
x86 allocation. The x86 adapter now uses the same `OwnedTables` implementation
as ARM. Full actual-root inspection still precedes exclusive admission. Runtime
plans verify the changed paths, exact expected words, every initialized page,
publication readback and intention commit; arbitrary backing/encoder aliases
remain forbidden. Publication/control/readback failures quarantine the owner.

Unlike ARM with HA/HD disabled, x86 prevents hardware descriptor-value changes
by initially setting A on **every** present ancestor and A/D on **every** leaf.
The immutable opt-in Format also rejects any present descriptor with those bits
cleared. These are fixed points of hardware's set-only A/D operations, as
specified in Intel SDM Vol.3A §5.8
([253668-085US](https://cdrdv2-public.intel.com/835754/253668-sdm-vol-3a.pdf)).
CET remains rejected, including its RO/D-bit shadow-stack interpretation. No
access/dirty accounting or software clearing of live A/D bits is supported.
Absent descriptors remain zero. The generic memory-owner contract is unchanged.

The shared mapping lock and authenticated CPU-local mask still cover the whole
transaction. Exact-word comparison now tolerates **no** A/D difference. Break,
bounded NMI shootdown/ACK, make, second completed shootdown and backing-retirement
order are unchanged. This does not turn TSO into a synchronization contract.
Full audits remain available for diagnostics and independent host tests. x86
KVM concurrency remains unverified under the requirements stated above.
