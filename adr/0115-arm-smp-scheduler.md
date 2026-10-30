# ADR0115: fixed-CPU native cooperative schedulers

Status: accepted for the documented ARM/KVM scope on2026-10-29 after independent
source/design review and final six-stage evidence reconciliation. See
[audit](../audits/2026-10-29-smp-final-source.md) and
[acceptance](../tests/runtime-performance/smp/ACCEPTANCE.md).
Native4=30.99, Linux4=30.20, native1=31.48runs/min; no artifact promotion.
Presentation-specific contention remains unmeasured. Owned native Rust worker
failure is isolated; arbitrary foreign/masked panic remains fail-stop. Frozen
owner-local decoder work is allowed, ADR0119 is withdrawn, and x86 remains oneCPU.

## Decision

ARM virt/KVM is the implementation/acceptance target. Preserve x86 sources and
provide a one-CPU implementation of the same topology/affinity/wake interfaces.
Discover enabled CPU affinities through ACPI and reconcile with pinned Limine MP
handoff. Prefer Limine MP to a second PSCI trampoline, subject to its actual
translation/stack contract. Retain all boot metadata until every admitted CPU
has left it. CPU startup never grants access to unsynchronized native services.

CPU0 alone owns boot discovery and shared-resource initialization. Each admitted
CPU owns permanent boot and exception stacks, local GIC redistributor/CPU
interface, timer, interrupt depth/mask stack and dispatcher. TPIDR_EL1 remains
the actual ABI TLS pointer (mlibc TCB+128 on ARM); it must not be repurposed as a
per-CPU base while C++ runs. CPU identity uses architecture-owned affinity
lookup independent of TLS. Publish initialized CPU records with Release; APs
Acquire before using them, install the owned shared roots/MAIR/TCR and complete
local synchronization before publishing online. Offline/failed CPUs receive no
application ownership. Distributor initialization is once; local GIC setup is
per CPU. SGIs do bounded notification only, never dispatch or allocate in IRQ.

Each CPU exclusively dispatches its scheduler. Task creation transfers a Send
owned task/stack/TLS package to the selected CPU through a bounded native queue;
no serialization, process boundary, message bus or daemon. Existing non-Send
owner-local work stays owner-local. Global monotonic task IDs prevent aliases.
Admission failure returns/drops ownership only after locks are released. No
scheduler guard or task borrow survives context switch; IRQ-token handoff stays
on its originating CPU and restores that CPU's LIFO mask state.

Wait registration, condition recheck and wake selection use one explicit
acquire/release synchronization domain. Publication occurs before wake; waiting
and its generation are published under the wait lock, then that lock is released
before switching. Remote wake can change Waiting to Ready before switch without
allowing a second CPU to dispatch the task. Exactly one home CPU dispatches it.
Timeout and wake compete for the same generation. A parked dispatcher checks
its wake epoch/ready queue with local IRQs masked, arms the local deadline and
uses the architectural WFI/pending-SGI handshake before unmasking. No lost edge
may be justified by local IRQ masking alone. Wake increments/publishes state
before sending SGI; IRQ handler merely acknowledges notification.

A secondary worker panic is terminal for that worker, with explicit failure and
retained unsafe-to-reclaim resources. Panic state must be CPU/thread aware; a
panic while holding a kernel lock requires explicit fail-stop handling, never
unlocking possibly inconsistent state. Normal peers continue for the tested
worker-boundary case. General restart is not promised.

## Trade-offs, verification and scope

Fixed placement avoids migration/TLS/stack ownership races but can imbalance
work; bounded queues must reject honestly. Measure million-wake latency and
contention before acceptance. Stage1 proves actual per-CPU timer/SGI delivery;
stage3 proves 1,000,000 wakes and idle races; stage4 proves worker panic progress.
The one-CPU path must preserve existing image outcomes. Measurements pending.

No preemption, migration, x86 SMP, GPU, timer-latency optimization, allocator
replacement or Ladybird source/archive changes. Component crates remain safe;
architecture entry, registers and barriers stay in arch/ and board/. Every new
unsafe site needs an exact unsafe_budget.toml entry and reviewed justification.

## Stage1 implementation checkpoint (not whole-stage acceptance)

The focused `test-smp` image selects an explicit four-CPU closed launch contract.
The original single-CPU launch policy still rejects altered CPU counts. Red
run.9HFEqdq8 boots normally at four virtual CPUs but lacks per-CPU delivery;
the new classifier rejects it. Green run.JWwvCwOy receives real timer and SGI
interrupts on all four CPUs and exits normally. Compact hashes/markers are in
tests/runtime-performance/smp/stage1-{red,green01}.json. No scheduler, shared
allocator, application execution, or one-CPU regression acceptance follows.

Limine MP0.6.5 supplies retained AP descriptors; its Release goto publication
hands off immutable Boot data. ACPI UID/MPIDR and GICR_TYPER determine identity;
Aff0>=16 (SGI RSS) is honestly unsupported in this bounded first implementation.
Every AP changes to its own image-backed64KiB boot stack before Rust/SIMD use;
exception stacks are16KiB. TPIDR_EL1 starts zero independently on each CPU;
TPIDRRO_EL0 names the private per-CPU IRQ record, leaving TPIDR_EL1 for mlibc.
No EL0 exists. No AP calls shared heap/Host/console or any foreign callback.

The secondary-root capability originates solely from Active's retained verified
final/transition trees. CPUs verify controls/identity and use the existing
two-half break-before-make transition, then read back roots and controls.
CPU0 freezes all table mutation before publishing any AP entry; old loader,
transition and final storage are retained. Broadcast invalidation evicts peer
translations but does not change their private TTBRs or the immutable trees.
This extends the transition's former sole-active-native-PE precondition only for
this frozen-tree admission. It does not authorize concurrent mapping mutations.

The stage1 IRQ entry is a bounded counter-only bring-up vector. It does not yet
replace the normal runtime's sole-CPU controller/IRQ context contract. The GIC
local setup follows the existing Controller initialization; distributor setup
remains exactly once. Consolidation into the normal per-CPU runtime is required
before scheduler/application activation. STOP uses masked recheck/WFI/unmask and
SGI notification; each AP acknowledges before CPU0 declares success.

Unsafe ceilings added: arch/aarch64/smp.rs32 (MP section/entry ABI, retained
stack/root/MMIO accesses and privileged registers); memory.rs16->18 (secondary
capability activation and root switch); kernel/src/main.rs34->35 (terminal
bring-up call). No unsafe component crate or dependency/archive change. Exact
ceilings remain subject to independent review before ADR acceptance. Assembly
layout assertions cover the per-CPU record and pinned MP structure size; assembly
itself is trusted code despite not increasing lexical unsafe counts.

Primary MP contract: https://github.com/Limine-Bootloader/limine-protocol/blob/trunk/PROTOCOL.md#mp-multiprocessor-feature
Pinned in-use Rust definitions: limine0.6.5 src/mp/{mod,aarch64}.rs.

## Shared wait domain, local execution

Keep Scheduler/Core/Slot/contexts non-Send and non-Sync on their fixed home CPU.
Do not grant remote CPUs a scheduler reference. An Arc<WaitDomain> contains only
bounded numeric registration/state records under an acquire/release mutex and a
native Notify capability. A scheduler registers actual globally assigned task IDs
at publication and removes them after off-stack join. Registration retains no
stack/TLS/task pointers or closures.

For wait, the local scheduler holds its local mask, enters the domain lock,
checks the condition/deadline and publishes the token/current generation. Then
it marks its local slot Waiting and releases all locks before switching. Remote
wake selects current Waiting entries under the same lock, publishes Woken, then
notifies each affected CPU after unlocking. Home dispatch consumes the outcome
under that lock; deadline expiry competes there too. A wake before switch only
changes shared metadata; it cannot dispatch the task on another CPU. Each new
wait increments a checked generation; no stale timeout snapshot is written back.
Local join remains local until the explicit remote lifecycle API is implemented.

The existing constructor keeps the sole-home path. A new unsafe constructor
binds a local instance to the shared domain/CPU without making it transferable.
This adds one unsafe constructor site to the scheduler budget; no unsafe code in
the wait-domain module. A bounded Notify implementation must only issue native
notification, never dispatch, allocate, block or call foreign code. IRQ handlers
still never enter the scheduler or domain. Actual SGI/WFI/deadline acceptance and
Send task handoff require guest evidence, not the state-model tests below.

Each domain additionally has a monotonic per-CPU wake epoch. Dispatch snapshots
it before running; the idle path must mask IRQs and recheck before programming
its deadline/WFI. This covers an IPI serviced before masking; an IPI arriving
after the check is pending while masked and wakes WFI. Domain wake publishes its
outcome, then increments the epoch before native notification. Epochs are not
condition tokens and do not replace registration under the wait lock.

A Slot retains its domain registration until off-stack destruction, including
never-started scheduler teardown. Slot Drop unregisters before dropping its task,
stack and TLS, with the domain lock already released during those destructors.
This avoids leaked finite registration capacity on abandoned pre-run setup.
The new host-model constructor test adds one unsafe test site; it never executes
a privileged context switch and checks capacity recovery across two schedulers.

Implementation checkpoint: stage3-wait-domain.json retains the bring-up-only
red guest,13 scheduler model tests (including10000 real host-thread publication/
registration races),3 SMP verifier tests and1 launch-contract test. Native ARM
owner-ledger and x86 CXX retain sole-CPU behavior. This is not guest scheduler
SMP acceptance: no secondary dispatcher, real remote park/SGI/WFI or million-
iteration result exists yet. Actual Send task admission is also still pending.

## Focused four-dispatcher integration

The stage3 image lends real Frames to each admitted CPU. Each CPU constructs,
uses and destroys its own pinned Scheduler, PageStack and ProbeTls, with a CpuHost
that authenticates the current CPU on mask/clock operations. The shared wait
domain's Notify issues SGI1 to the already authenticated GIC affinity. No remote
scheduler pointer or context is published. First each task parks to a real local
timer deadline; then a four-CPU turn ring exercises condition publication and
remote wake. TLS and home identity are checked on every receipt; all tasks join
off-stack before physical/heap reclamation checks.

Idle snapshots the domain epoch before dispatch, masks locally, rechecks and
programs the physical timer deadline before DSB/WFI. Pending SGI wakes masked
WFI; IRQ restoration lets the bounded assembly handler acknowledge it. A finite
watchdog deadline permits explicit failure of stalled tests; it is not counted
as an SGI wake. Timer PPIs deasserted by reprogramming are acknowledged without
counting a timer event, rather than treated as an unknown interrupt. This keeps
stage1's timer proof dependent on actual ISTATUS while tolerating cancellation.

The initial ring has4096 receipts to validate integration. Only a completed
million-receipt run may emit the stage3 million marker. Latency is publication-
to-next-CPU receipt, with count/min/max/sum and log2 nanosecond histogram, including
scheduler/mask/IRQ costs. It is not an isolated hardware IPI latency measurement.
Send task handoff still needs separate implementation before stage3 acceptance.

## Spawn ownership transfer

SpawnTarget is an opaque scheduler identity/affinity capability with no Core or
context pointer. It can assign a PreparedThread remotely; only that target
scheduler accepts the prepared identity. TaskTransfer owns a SendTask plus
Box<dyn Stack+Send> and Box<dyn Tls+Send>. SendTask has separately typed Send
closure/foreign bodies; conversion to owner-local Task happens only at receiving
spawn. There is no blanket Send assertion for Task, Scheduler or opaque captures.
The foreign constructor retains Task::foreign's unsafe lifetime/exit contract
and additionally requires C:Send (one new unsafe constructor budget site).

The focused image publishes four actual SpawnTargets; CPU0 allocates and submits
four packages through one bounded slot per CPU (three remote transfers). Each
home takes exclusive ownership and checks its target before publication. Queue
guards end before spawn or owner destruction. This is direct ownership transfer,
not byte serialization or a service-message transport. Real identity/TLS/home
checks and off-stack joins remain mandatory. Production personality integration
and remote join lifecycle are still stage4 work.

## Stage3 measured result (2026-10-28)

The later million test supersedes the pending status of the incremental sections
above. run.LIdCHSpY passes4096 actual receipts but intentionally fails the million
verifier. run.8bxOnPG5 passes the full focused gate with typed CPU0-to-home Send
ownership, four real timer deadlines, per-CPU SGI service and off-stack joins.
Every CPU receives250000 turns; frame/heap availability restores exactly.
Publication-to-receipt latency: count1000000, min528ns, max688816ns,
sum2670296752ns, mean2670.296752ns. The full log2 histogram and per-CPU IRQ/idle
counts are retained in tests/runtime-performance/smp/stage3-million.json.
No host pinning was applied to this focused512MiB guest, so these are neither
isolated IPI costs nor browser performance claims. The evidence verifier checks
numerical CPU counts, actual timer/SGI IRQs, nonzero SGI idle wakes, latency
bounds and histogram sample conservation. ADR acceptance remains pending review;
production personality, executor parked-owner and worker failure are stage4.

## Host-compatible secondary admission

Split discovery/preparation from MP release. Preparation borrows the authentic
Active/Runtime/ACPI before Host construction, copies the retained root handoff
and discovered redistributor/affinity assignments, and does not start APs. CPU0
then transfers Active and Runtime to the real BootstrapHost. Its existing IRQ
vectors, timer, device bindings and callback admission remain owned by Runtime.
Only reserved SGI1 wake delivery is added to the primary bounded assembly IRQ
handler; it must not mask that source after its first delivery. APs install their
own stacks/timer/redistributor and enter the same retained shared root regime.
Freeze mapping changes until every AP acknowledges entry, then publish shared
Host work with release ordering. Device State remains CPU0-owned; AP operations
use the already separated mask/heap/counter/mapping services. No cloned Runtime
or synthetic Host may stand in for this integration. A separate focused smp-host
gate must fail on bring-up-only execution before proving native Host service
entry and continuing CPU0 timer/device-runtime operation after secondary join.

This split adds seven architecture SMP unsafe sites: prepared handoff contract
and old-exercise caller, Host-start contract, primary wake binding, BOOT release
publication, start notification and final stop notification. Primary interrupt
code adds two sites for its exclusive SGI binding contract and retained MMIO/
Binding construction. Kernel main adds two calls carrying the retained owner
handoff into preparation and Host start. Exact ceilings are in unsafe_budget.toml.
The safe native Host workload masks locally, allocates/maps/protects/unmaps64
owners per CPU, checks returned contents, and calls device dispatch only on
CPU0. Each AP separately notifies CPU0, whose original IRQ handler counts SGI1
without masking it. Mapping mutation is frozen only during AP root admission;
a release work gate opens parallel service entry after all ready acknowledgements.

Host gate IRQ accounting separates primary self-test delivery before WORK from
AP notification afterwards; identical SGIs may coalesce, so one IRQ per send is
not required. AP completion is established independently by release/acquire
work_done counters. Primary SGI enable waits for the discovered redistributor's
RWP bit to clear, matching the controller's existing bounded register protocol.

Host integration evidence: stage4-native-host.json retains bring-up-only red,
first native timeout, and green run.DDcf402s. The real BootstrapHost completes
256 maps/unmaps and512 protects across four CPUs, with returned contents and
exact physical availability restoration; CPU0 device dispatch survives. Per-CPU
workload4274416/4274112/4274320/4272112ns includes barriers and dispatch, not
isolated mutex cost. Stage2 fault stress and one-CPU input IRQ regressions pass.
No foreign pthread or browser SMP acceptance follows from this Host probe.

## Real Host scheduler admission follow-up

Before foreign entry, the focused Host gate must also dispatch a task on each
authenticated native ClockIrq home, exchange1024 cross-CPU wait/wake receipts,
and join all four task/stack/TLS owners off-stack with dispatcher TP restored.
ClockIrq captures its actual CPU at construction and checks it on every Host
operation. A shared BootstrapHost does not authorize using a peer scheduler.
The gate uses the already verified Homes/WaitDomain ownership interface; it does
not accept probe-only CpuHost dispatch as evidence for the production adapter.
Four permanent scheduler metadata allocations are retained; actual page owners
must restore. The focused runner adds four unsafe sites for Homes construction,
scheduler construction, permanent pin retention and authenticated TP inspection.
No foreign pthread or panic acceptance follows from this intermediate gate.

Evidence: run.qJaz0OCT fails the new scheduler marker after completing the old
Host workload; run.tiFIu9ks passes1024 receipts (256 per CPU), exact home/TP
checks, four joins and physical backing restoration. Host verifier tests and
source policy pass. x86 threads run.bCM2gsT9 and ARM owner-ledger run.0OBddO28
pass with the authenticated ClockIrq adapter. The ARM threads selector rejects
before guest launch (existing x86-only case), so it supplies no ARM evidence.
The ring polls idle dispatch; no real-Host WFI or foreign pthread claim. Its
per-CPU Host ns includes the added scheduler workload, unlike the earlier
mapping-only gate. Full stage4 remains RED. Compact record: stage4-host-schedulers.json.

## Topology correction required before acceptance (2026-10-29)

The user's four-vCPU acceptance setup is not an OS topology contract. Current
production code incorrectly inherited four-element boot/IRQ/panic state and
four-CPU admission from its first focused images. This is an open implementation
defect, not an accepted platform limitation. No final SMP acceptance is claimed.

Use the actual authenticated Limine/ACPI CPU set for online count, per-CPU
resources, start/stop acknowledgements and scheduler domains. A documented
representational/resource ceiling is distinct from the actual CPU count;
never require count==ceiling. Allocate large boot/dispatcher stacks only for
present CPUs. Preserve bootstrap CPU responsibilities as ownership established
at startup, not a browser-specific scheduler rule. Scheduler/Homes/task-transfer
mechanisms must remain usable by unrelated native components.

Before further decoder integration, add focused topology red-green evidence for
one, two, three, four and eight ARM guest CPUs. Existing four-party stress rings
remain deliberately four-party fixtures. They do not justify fixed-four checks
in production admission, IRQ tokens, resource authority or task placement.
x86 remains one CPU under its documented deferred-SMP contract.

Topology bring-up checkpoint: stage1-topology.json retains an actual two-CPU
RED (old exact-four admission), followed by passing1/2/3/4/8CPU ARM/KVM guests
on spark-3. Each admitted CPU acknowledges its own timer and SGI. The independent
auditor reviewed the core and verified the two-CPU RED/GREEN raw evidence; the
remaining matrix is operator-verified, not independently accepted. This does not
qualify generic scheduler/service placement or a topology-wide memory stress gate.

Preparation is one-shot even on failure. CPU_COUNT and stack-top publication are
preparation metadata, not admission evidence. A failed preparation may retain
numeric stack tops after its page owners unwind, but cannot release an AP or be
retried. Consumers must use the separate ready/admission state. The64-slot ceiling
does not imply arbitrary64CPU GIC topology: Aff0>=16 still rejects without RSS.

Runtime extraction: smp_runtime owns per-CPU schedulers, discovered-count domain,
ready/stopped masks, dispatcher identity and idle/IPI handling. Application-local
HomeService hooks perform queue admission and retirement; the mechanism contains
no HTTP, Ladybird or pthread policy. browser_smp supplies those hooks, including
HTTP exit supervision. The primary dispatcher invokes the same application
hooks, permitting cooperative services to share CPU0 on a one-CPU topology.
The six existing unsafe sites move with the mechanism to smp_runtime.rs; there
is no unsafe-site growth. Native runtime has its own native-smp feature.

Primary dispatcher ownership correction (2026-10-29): allocate the same retained
per-CPU dispatcher stack lease for the bootstrap CPU as for APs. After application
setup and before its nonreturning dispatch loop, enter that owned stack once via
the existing AAPCS64 context initializer/switch. The old bootstrap stack remains
retained (including any captured setup borrows); this is not task migration or a
second scheduler. A private architecture entry restores the authentic per-CPU
IRQ token on the new stack before invoking the closure. No unwind may cross its
extern-C entry; infrastructure panic remains terminal. Native worker recovery is
unchanged. Dispatcher authority requires current scheduler dispatcher identity,
TP=0, admitted CPU and SP inside that CPU's actual retained stack allocation.
Never infer the original Limine stack bounds or weaken personality mapping
headroom. Caller-supplied stack profile also applies to CPU0. The architecture
entry adds explicitly budgeted unsafe operations in arch/aarch64/smp.rs only.

Observed bootstrap TP correction: the pre-dispatch register is the inherited
value0x1de7ec7edbadc0de on the focused guest, not zero. Requiring zero before
entry rejected legitimate bootstrap state. Scheduler now tracks whether any
task context was entered; primary stack transition requires the pristine
dispatcher. Only then may Context initialization replace inherited TP with
native TP0. All subsequent dispatcher/mapping authentication still requires0;
no live personality TLS or previously dispatched context can be discarded.

Generic runtime gate: a dedicated smp-runtime image contains no browser archives.
Each actual CPU receives two owned SendTask packages and retires both on its home.
A task ring uses wait/wake tokens for128 turns per task; one CPU must execute both
tasks cooperatively. Each turn also allocate/maps/protects/unmaps authentic Host
backing. This is supplemental mapping/retirement coverage, not all-CPU post-unmap
fault proof (that remains a separate gate). New verifier must first reject an
image which only reports topology bring-up. Test code remains safe Rust; one
trusted main start call receives an explicit unsafe budget increment.

## x86 Goal1c terminal bring-up checkpoint (2026-10-30)

The q35 `smp` image now admits four CPUs through retained Limine MP0.6.5
metadata reconciled exactly against MADT UID/APIC pairs. Logical CPU0 is the BSP.
Only that focused profile selects the separate pinned SMP QEMU and reviewed
`-accel tcg,thread=single -smp 4` opt-in. Existing one-CPU profiles retain their
original executable, CPU options and launch bytes. No x86 scheduler, personality,
executor or native service admission follows from this checkpoint.

Each AP switches stacklessly to its permanent Frames-backed64KiB stack before
Rust entry. All64 representable CPUs have distinct image-owned GDT/TSS and
NMI/#MC/double-fault/IRQ IST storage in the SMP image; non-SMP images allocate
one record. An AcqRel claim excludes resource reuse. The final root capability
originates from Active's actual-root inspection and captures the primary controls,
PAT and full bounded MTRR state. Before MOV CR3, an AP installs its private fault
resources and verifies matching controls/cache state; only the explicitly admitted
FP-control differences may be synchronized. PGE/PCIDE are forbidden. The shared
root and retained metadata remain frozen for the entire terminal test.

The terminal gate transfers the primary Runtime's LAPIC/deadline programming
exclusively into the per-CPU gate, and never uses that Runtime again. It does not
clone the primary controller. APIC register operations always address the executing
CPU's local controller. x2APIC is selected when CPUID offers it; otherwise use
the already-owned UC xAPIC mapping. The pinned QEMU currently exposes xAPIC only;
x2APIC guest execution remains unverified. Every CPU separately checks deadline,
invariant-TSC and exact CPUID.15 frequency before programming its local compare.

GS_BASE identifies the CPU-private bounded IRQ record. FS_BASE remains the ABI
TLS register under ADR0059, initially zero in this terminal image. No SWAPGS or
user mode is admitted. IRQ entry calls no Rust/allocator/scheduler/foreign code;
it saves all touched GPRs, counts actual delivery, records the actual IRQ SP,
acknowledges the local APIC and IRETQs. Timer/IPI gates use private IST4. The
supervisor verifies every observed IRQ SP lies in that CPU's IRQ stack, alongside
nonzero numerical timer/IPI counts. AP idle uses masked STOP recheck followed by
STI/HLT; STI's interrupt shadow closes the pending-IPI/check/HLT race. Every AP
acknowledges stop before CPU0 reports success. Resources remain retained.

`run.fuIHdzut` timed out before console because the harness labeled the new v4
contract module as v2. QMP diagnostics located the fail-stop in early kernel
launch admission. The generic label selection now derives from the exact selected
contract; an executable regression covers all relevant contract versions.
`run.OCT9R3yB` passes four real timer/IPI/IST checks. `run.PlQIX8Ul` repeats that
gate after adding per-CPU counter capability and initial FS/GS checks. Both have
exit33 and the stricter x86 numerical-evidence verifier. The full host suite and
all16 default one-CPU images pass in run.HyMWEoWu. The additional preserved
Browser closure passes in run.ZXjzD0Wp after explicit historical-source provenance
and finite fixture-window repairs, with108 input ACKs, actual HTTPS and clean
quit. Thus this stage1 checkpoint is green; stages2–4 remain open. See the
[x86 evidence index](../tests/runtime-performance/smp/x86/README.md).

Unsafe changes: faults10→12 for the BSP wrapper/private-index installer;
transition4→6 for AP root entry and its checked CR3/control transfer; smp.rs30
for retained handoff/assembly/IDT, CPU-local MMIO/MSR and terminal supervisor
operations. Exact ceilings are recorded in unsafe_budget.toml; this checkpoint
is not an independent soundness-review claim.

## x86 fixed-home scheduler checkpoint (2026-10-30)

The focused x86 gate now uses the same production Scheduler, Homes and
WaitDomain without adding architecture cfgs to those implementations. GS is
per-CPU identity; context switches change FS only, following ADR0059. Each CPU
owns a LIFO IRQ-token stack authenticated against its actual GS identity and
private IRQ IDT. Wrong CPU, stale generation and out-of-order restoration cannot
restore IF. Assembly IRQ/NMI entries never call the scheduler or allocator.

CPU0 creates all four native tasks through their bounded home queues, including
three remote Send transfers. Each home alone installs/dispatches/joins its
scheduler and owns its stack/TLS retirement. Native probe TLS is not an mlibc TCB.
Idle retains the local mask across the WaitDomain epoch recheck and per-CPU
TSC-deadline programming, then uses `STI; HLT; CLI`. STI's interrupt shadow closes
the final check-to-halt window; restoration consumes the same local token.

GREEN spark-2 `run.muaOJe1Y` proves1000000 cross-CPU receipts,250000 per home,
zero lost wakes, real timed waits/deadline IRQs, actual HLT/IPI wakeups, isolated
TLS, fixed scheduler identities and joined task ownership. The executable x86
verifier requires all those counts. This was the focused stage3 checkpoint. Production Host/personality/executor
and Browser admission are recorded in the retained-native-Host section below. Stage2's full positive and negative gates also pass (ADR0116). TCG
counts are correctness evidence only, with no performance or x86 KVM claim.

The final refinement (`run.yb8XriHh`) exercises the production architecture Host
IRQ-token entry points, prepared topology count, genuine foreign/stale/order
rejections on every CPU and exact task stack/TLS frame restoration. An AP that
has not admitted its local token stack cannot fall back to CPU0's legacy stack.


## x86 retained native Host (2026-10-30)

The production adapter now retains CPU0's original Runtime, timer binding and
IRQ IDT. Native admission patches only the private NMI/wake slots and IST4
selection while local IRQs are masked; APs own their local IDT/GDT/TSS/IST and
deadline resources. All roots acknowledge admission before Release publication
of native work. The architecture's actual GS identity authenticates every local
IRQ token, mapping call and dispatcher stack; shared Homes/WaitDomain retain
their ARM-proven locking and Acquire/Release discipline. FS remains task TLS.

The native runtime gate passes in `run.ErHU3EUb`, including eight actual joined
tasks, cross-home mapping operations and fault-after-retirement on every home.
The million-wake production-IRQ regression remains green in `run.5h0TY401`.
Device routes consume authentic PCI/DMA sources and live destination receipts;
x86 reserves real direct-MSI bindings, ARM retains its ITS ownership backend.
The preserved four-CPU Browser closure passes in `run.SAUljzXS`, with genuine
public pthread/TLS/joins, owned worker panic, remote executor wake, both HTTPS
loads and the unchanged108-input/IME/raster/clean-quit gate. A prior Browser allocation failure remains retained as an unresolved observation;
it does not recur with frame-failure diagnostics in the accepted run. The ARM
service-adapter regression passes in `run.tXyt2yml`: genuine IRQ/HTTPS delivery,
public pthread fixture,64 actual enqueue notifications amid64 injected source
wakes, HTTP worker-panic peer progress and joined shutdown. Its corrected test
counter excludes device-source wakes, and its panic-progress fixture explicitly
wakes CPU0 as well as1/3 before requiring their dispatcher progress. Production
scheduler/executor behavior is unchanged by those fixture corrections. No x86
KVM concurrency claim follows.


Final one-CPU Browser regression passes in `run.jTcsw5Yu`, and all16 default
one-CPU guest verdicts pass in `run.0rtlOSyl`. Final four-CPU AP bring-up passes
in `run.mRxnu2Kh` after making the assembly stack-top Acquire explicit with
LFENCE, matching ARM's LDAR rather than deferring the publication boundary to
the later Rust entry. The same change retires `X86-SMP-DEFERRED`; no x86 KVM or
x2APIC runtime acceptance is inferred.
