> SMP scope correction (2026-10-29): the experimental ImageCodec replacement
> is withdrawn. Preserve frozen Ladybird execution semantics; qualify the OS's
> ability to run existing pthreads, not newly introduced browser parallelism.
> ADR0119 and codec-* evidence below are historical, not active acceptance gates.

# ARM SMP execution plan — 2026-10-28

Status (2026-10-29): all six stages are complete within the explicit user-corrected
OS-only scope. Final native4=30.99, retained Linux4=30.20, same-runtime native1=31.48.
No default artifact promotion: four CPUs trail the one-CPU control. See
[ACCEPTANCE.md](ACCEPTANCE.md) for the requirement/evidence matrix, independent
disposition and explicit limitations. Earlier checkpoints below remain historical;
owner-local Ladybird decoding is allowed and codec replacement is withdrawn.

The user request is the acceptance contract. ADR0115–0117 are drafts before
implementation. Each numbered gate must retain a failing guest observation and
its corrected passing guest before work advances to the next numbered gate.
Compilation/model tests supplement, never replace, these observations.

1. Secondary bring-up: inspect the pinned Limine MP contract and existing ARM
   takeover, GICv3 and timer paths. Retain MP responses/boot memory; discover CPU
   affinity and redistributors from ACPI. Admit only CPUs on the validated shared
   translation regime. Give every CPU permanent boot/exception stacks, local
   timer/IRQ state and TLS initialization. Verify each CPU's timer IRQ and SGI
   sent by CPU0 in a focused image. Run all existing one-CPU image cases; record
   pre-existing failures independently. Do not release application work yet.
2. Shared services: enumerate every sole-CPU/IRQ-mask protected state, replace
   exclusion with explicit acquire/release locks or ownership protocols, and
   document lock order. Exercise concurrent frame allocation, map/protect/unmap,
   owner ledgers, heap and surface lifetime. Test actual revoked access faults
   on each of four CPUs and quarantine on publication failure. Prove the BBM
   journal/retirement protocol completes broadcast invalidation before reuse.
3. Scheduler: one instance per fixed CPU, Send admission, global task identities,
   cross-CPU condition/wake serialization, SGI WFI wake and real deadlines. Run
   1,000,000 cross-CPU wake iterations without losses; retain latency distribution,
   elapsed time and exact configuration. No lock or foreign borrow spans switch.
4. Personality/executor: fixed affinity at spawn, owner-only web dispatch and
   destruction, producer publication followed by owner IPI. Verify real existing
   pthread entry/TLS/exit/join and wait tokens. A secondary worker panic must
   terminate that worker explicitly while other CPUs keep making progress.
   General component restart is separate. Inventory C opaque capture transfer
   contracts instead of asserting arbitrary pointers are Send.
5. One accepted-candidate Google run: 4 vCPUs/8 GiB, unchanged candidate archives,
   real HTTPS consent/search/scroll, inspected actual captures and input evidence.
6. Official Speedometer2.0: one run per accepted candidate/configuration, native
   4 CPU, stock multiprocess Linux 4 CPU, native 1 CPU. Same QEMU binary/build,
   CPU model, host per-vCPU pinning, memory and Ladybird revision. Record all
   scores and caveats, and profile explanations if native loses. Promote no
   default artifact unless native4 exceeds both Linux4 and native1.

## Runner and immutable inputs

Initial read-only spark-3 inventory: hostname spark-acb5, 20 online logical CPUs,
/dev/kvm accessible. CPU5–8 each have distinct thread_siblings_list, identical
MIDR 0x410fd851 and max frequency 3900000 kHz. They are the provisional four
physical execution CPUs (guest CPU0–3 -> host CPU5–8). The one-CPU run uses CPU5.
Revalidate topology, online/allowed masks and workload occupancy before launch;
pin actual QMP-reported vCPU thread IDs before RESUME, not just the QEMU process.
Pin emulator/I/O threads consistently on CPU9. Run comparisons sequentially;
record unrelated occupancy and actual per-thread affinity. No topology inference
from lscpu CORE alone (IDs repeat across clusters).

The existing Linux comparison VM was found at -smp 1/-m 8192M, CPU host,
virt-8.2/gic-version=3, with all threads allowed on CPUs0–19. It is not currently
a matched SMP comparison. Preserve its configuration before any restart/change.
The intended immutable native candidate is the accepted
osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c.
Verify every archive, bridge, mlibc pin and official benchmark manifest against
that candidate at build and final acceptance; do not rebuild the archives.

## Evidence and reviews

Retain compact stage records, exact commands/configuration, source/artifact hashes,
red and green markers, per-CPU results and relevant captures here. Raw build,
serial, QMP and profile logs stay on the runner with paths and hashes. Record
errors honestly; a timeout is never success. Avoid full browser runs in gates1–4.
Measure lock contention/hold time and wake latency in focused guests before
accepting the design. Focused service timing/lock measurements and the initial
three-configuration browser comparison are retained. Later service changes
require new evidence.
Independent I1–I12 design review is required before accepting the ADRs; independent
milestone audit applies per GOAL section6. Unsafe changes need exact budget
entries, an ADR and independent review. Components retain forbid(unsafe_code).

Excluded: preemption, migration, x86 SMP, GPU, timer-latency tuning, allocator
replacement, Ladybird/dependency/benchmark changes and full component restart.

## Current checkpoint and next work

Latest prerequisite: run.nIWKVVw6 passes native capture quota red-green with
nested run/destructor dispatch,8 exact capture lifetimes and pointer-identical
retries. See stage4-delivery-reservation.json. Next is actual BrowserOwner
integration: configure32+128 native slots, keep Delivery inside owner-local
foreign capture, acknowledge only after callback/descriptor teardown, and
connect the CPU2 worker plus source/worker wake tokens. Generic executor
reservations are now qualified; production lease wiring is not yet accepted.

The bounded HTTP Supervisor prerequisite also passes: stage4-request-supervisor.json
retains both red/green pairs, lifetime reservations, cross-CPU cancellation during
unwind and independent review. The device prerequisite now passes in
run.3hpny2Vs: real initialized NIC ownership moves toCPU2; CPU0 old authority and
wrong-home operations are denied. Strict authenticated GET→13 real input actions
and presentations→HTTPS response ordering is checked by the harness and independent
auditor. Compact records retain negative controls and rejected intermediate runs;
see stage4-device-handoff.json and inspected stage4-device-captures/. ARM1 network
passes; x86 network builds without SMP acceptance. The real Manager/output
prerequisite now passes red-green in run.oni8p8Ro: authentic CPU2 task runs the
reusable native_http Worker, CPU0 receives real response buffers and terminal,
and bounded output survives a held header Delivery. See stage4-http-engine.json.
Independent source review confirmed teardown and fixed-home rules. This probe
polls/yields; it does not yet prove owner IPI delivery. Cancellation now passes
red-green in run.tNiblzuP with a real incomplete chunked session, blocked output,
held Header Delivery, reserved Cancelled delivery and empty Engine state after
worker acknowledgment. See stage4-http-cancel.json. The actual Manager panic
gate now passes red-green in run.Ks1bFeUQ: actual perCPU unwind witness after
Engine/FixedNet destruction, peer0/1/3 progress, WorkerFailed on CPU0, Exit42 and
off-stack join. Ordinary error and missing failure-accounting negative controls
fail explicitly. See stage4-http-panic.json. Next: production BrowserOwner
service integration with fixed CPU2 native worker scheduling and IPI wake,
foreign callbacks/GC staying on the engine owner, bounded delivery leases and
queue-capacity handling. No full-browser rerun before those focused gates.

Executor source wake now passes red-green in run.xJvVIL0p: a forced remote
publication after the owner source check cannot be lost, because epoch is read
before poll. Fallible task adoption returns ownership at full capacity. See
stage4-source-wake.json. Production native delivery reservations (including
active callbacks), lease-to-foreign-callback ownership and actual worker/owner
scheduling remain next; the atomic source fixture does not establish those.


ADR0118 prerequisite: stage4-native-operation.json records red/green owned Rust
panic routing through an authentic scheduler stack, unwind-time peer progress,
explicit Exit42/off-stack join and independent source review. The real pthread
fixture reuses this boundary and passes. No production HTTP failure guarantee
is inferred: production integration of the qualified supervisor/device primitives
remains next. All subsequent builds/tests execute on Spark runners; the user
prohibits local browser windows and local benchmark/test execution.

- Red run.9HFEqdq8: existing boot at four CPUs succeeds; stage1 verifier rejects
  missing per-CPU evidence. Green run.JWwvCwOy: all four actual CPUs enter the
  owned roots, receive timer/CPU0 SGI and stop cleanly before guest shutdown.
- Static assembly-layout assertions added afterward compile in
  run.JWwvCwOy/target/xtask/logs/run-1793185588845091103-3627743; no runtime
  behavior changed and no identical guest rerun was made.
- Existing12-case ARM non-browser matrix:11cases pass in run.xs9Ehulf invocation
  run-1793185303945144948-3565601. Network initially cannot bind8443; independent
  corrected network invocation run-1793185574827716049-3624381 passes. The old
  Linux comparison HTTPS service is restored, pid3631128, with fresh logs at
  /home/crab/Projects/AluminOS-linux-comparison/runtime/after-smp-stage1.jrnnu2mx.
  Linux VM itself, its affinity, browser and archives were not changed.
- Host fixture errors were repaired using the existing frame-owner boundary:
  real hardware owners compile in guests; numeric policy remains host-testable.
  All memory fixtures now use actual architecture paging constants. The stale
  ARM block-permissions assertion now tests the existing RO/RW/RX contract.
  Rust suites pass on spark-2; the corrected remote-display argument test and
  remaining Python/architecture tail pass separately. No failed test is waived.
- After those fixture changes, run.oYCsjoTB again passes four-CPU timer/SGI;
  spark-2 preserves the x86 foundation build. Independent design review of the
  unsafe secondary-root/IRQ boundaries remains pending; ADRs remain drafts.
- Stage2 red run.kXRYmYdl passes bring-up but the verifier rejects missing
  concurrent-memory/per-CPU-fault evidence. NumericFramePool now uses a pinned
  acquire/release mutex, with no new unsafe. The hosted four-producer test
  (16,384 leases, cross-thread destruction and exact reclamation) and all memory
  tests pass. The attempted crate-wide forbid was reverted: this trusted crate
  already has explicit unsafe admission/publication APIs, unlike components.
- Initial focused run.K9vbUcsK admitted only the physical-frame subtest,
  before the later shared mapper implementation below.
  run.K9vbUcsK passes 16,384 actual physical allocations and exact reclamation
  across four CPUs in 49,861,856 counter ticks at 1 GHz (49.861856 ms for the
  entire subtest, not a lock benchmark). The full stage2 verifier still rejects
  this image: frame evidence alone is insufficient. x86 foundation builds in
  run.Muc9fU30; source policy passes. See stage2-frames-guest01.json.

- SharedMappings now consumes the exclusive permanent Active owner; a non-Send
  per-CPU context checks local controls/identity and guards the vector/mask
  transition. Full journal/owner mutations are serialized. No blanket Send/Sync
  is added to the raw table stores. run.M95vmAA9 passes1,024 map/2,048 protect/
  1,024 unmap operations. run.FoiVdJ0i adds1,024 actual retired-view faults per CPU.
- run.CaZjvDJD adds large views with actual block-leaf report deltas and tail
  fallback: each CPU records1,024 base faults and64 interior/tail faults, with
  all views primed on every CPU. Instrumented lock results:4,096 transactions,
  3,054 acquisitions with a failed CAS, summed wait30,436,432 ticks, summed
  held20,742,480 ticks, max wait230,896 and max hold197,424 at1GHz. Whole workload
  98,604,256 ticks; backing restored. See stage2-blocks-guest01.json for scope.
  A separate negative control disabling only the two TLBI instructions after
  CPU admission produces explicit guest failure; see stage2-tlbi-negative.json.
  Full stage2 remains red; normal Host/application execution is not admitted.
- run.0M9JlVSU adds2,048 real concurrent heap allocations with256-byte alignment
  and exact used-byte restoration. The native surface registry now owns a mutex;
  browser ThreadId remains its writer key, while the focused image uses actual
  admitted CPU identities to exercise the same generic implementation. Surface
  red run.MzSOAuhe catches retained empty-map metadata in an immortal fixture;
  green run.xXUGklsp destroys the quiescent Arc-owned test registry and restores
  heap used bytes49,072 ->49,072. All four CPUs complete256 publication rounds,
  reject wrong writers/retained-reader writes, read each peer's pixels, preserve
  allocation identity and keep Images alive across handle release.
- Browser candidate build run.HblfN7Bx links these registry changes with the same
  osrasterinterface01 descriptor. Every retained input and its original source
  rehashes to its manifest entry; see stage2-surface-browser-build.json. No full
  browser run or artifact promotion occurs. Host per-CPU masks, shared ledgers,
  thread registry and executor concurrency are still outstanding.

- ARM Runtime now uses authenticated per-CPU IRQ-mask ownership. Red run.X0OQbrKU
  rejects the bootstrap smoke's abandoned token; explicit mask_for_handoff fixes
  that cleanup on both architectures. Green run.hVorA9Ib completes256 real
  mask rounds per CPU, rejecting foreign/stale/out-of-order IDs without changing
  DAIF/depth and restoring both nested masks exactly. Host token-policy test
  passes, one-CPU input guest run.y64UtYiR passes, x86 foundation run.HLq7JwIj
  builds. See stage2-masks.json. This was the local adapter checkpoint; the
  subsequent Host integration is recorded below.

- BootstrapHost mask-only calls now bypass State/device Runtime entirely. Its
  old global MaskStack is removed; current-CPU depth queries and opaque-token
  restoration use the real architecture adapter. The focused guest calls that
  exact Host adapter: run.hMWfYb94 passes256 rounds on each CPU. ARM input
  run.wE6tbF5I and x86 one-CPU input run.7CvNx7bT pass; ARM write-text run.z3NiH7qL
  preserves intended fault evidence. Platform host suite, foreign-context suite
  and source policy pass. See stage2-host-masks.json. State/device/mapping and
  clock operations retain their prior ownership constraints; the whole Host
  still is not admitted for parallel use. Native mapping/ledger service split,
  thread registry and executor synchronization remain next.

Remaining stage2 and later inventory: shared state
includes acpi_host::State, frame_owner/frames, heap state, personality_backend's
Rc<SharedFiles>/RefCell waits/tasks, browser_owner RefCell state/surfaces/inputs,
services/executor UnsafeCell and busy flag, personality_threads records/initial,
and component_runtime globals. The existing thread name API only gets names;
Clone registers every child as native-cxx-child. Semantic raster/network/decoder
roles cannot be inferred from that name; inspect actual retained entry metadata
before finalizing ADR0117 placement. No arbitrary pointer-Send assertion is valid.
- Host allocation metadata now has its own mutex outside device State. The
  focused four-CPU guest run.X5pyVB1L registers/removes2048 real heap allocations,
  rejects wrong-size/duplicate frees, destroys metadata and restores heap usage
  exactly (49072 bytes). This still exercises the ledger service, not parallel
  admission to Host's complete allocation method. ARM1CPU input run.qtYtBZTq and
  x861CPU input run.oLcc2fmj pass the changed production path. Evidence:
  stage2-allocation-ledger.json. Mapping/personality ledgers remain outstanding.
- ARM production Host now consumes Active into SharedMappings through an
  architecture-owned HostMappings facade. Owned map/protect/unmap, MMIO extension
  and presentation share one table owner; x86 retains the one-CPU implementation.
  ARM input run.0CcbTANF and x86 input run.EPQBdjGp pass. Focused native
  owner-ledger run.rh2sFCea passes with the unchanged candidate archives (64 anon
  owners,32 VM views, pin/reuse/protect/exact retirement); it does not invoke the
  browser. Four-CPU shared stress run.hzRPZ97g passes its partial probes again.
  Evidence: stage2-host-mapping.json. Host state admission remains CPU0-only;
  production parallel personality service admission is still outstanding.
- Current-CPU mapping admission no longer accepts caller-supplied IRQ vectors.
  Authenticated MPIDR/vector/frequency records supply a checked non-Send context.
  Four-CPU run.jSuHxSkN and native owner-ledger run.Ve8x2DGz pass that entry.
  CounterReader now contains only TickScale, is structurally Send+Sync, and checks
  the admitted current CPU/frequency on every read. run.KrNVA7Ks shares one CPU0
  reader across four CPUs for256 rounds, checking all peer timestamps after each
  barrier at1GHz; run.jOh7iajR passes native owner-ledger with the checked reader.
  See stage2-current-admission-clock.json. The complete stage2 gate stays red.
  Next: move production mapping ownership outside device State and remove the
  CPU0 Runtime dependency from the parallel mapping entry, preserving x86's
  sole-CPU facade; then split personality ledgers and their real owner contracts.
- Mapping ownership is now outside device State. ARM HostMappings operations
  require no Runtime borrow and authenticate the calling CPU each time. x86's
  sole-CPU facade retains an affine immutable vector/root boundary, no copied
  device or timer ownership. Four-CPU run.S3UjLD5E now calls exactly this production
  HostMappings entry for1024 map/2048 protect/1024 unmap operations, with revoked
  access faults on every CPU. Native owner-ledger run.CV5VsKjA passes; ARM input
  run.tMgUxKDa, x86 input run.ho3PB8iK and x86 CXX run.QZ3kSfLe pass. Evidence:
  stage2-detached-mapping.json. BootstrapHost still applies its existing State
  admission around the service; that gate, callback context and diagnostics must
  be split before declaring the full Host/personality entry usable from APs.
- Owned mapping methods and ARM counter reads now use shared Host admission,
  without borrowing State. Authenticated CPU0 retains reentry/callback checks;
  APs ignore CPU0 device occupancy, and all CPUs obey sticky poison. Device
  State transactions also observe poison from shared mapping failures. Four-CPU
  run.4cAiigMg checks256 admission rounds per CPU with CPU0 device/callback states
  and final global poison; ARM native owner-ledger run.5ddSLj68 and x86 CXX
  run.cwNUH7W6 pass. Foreign-context suite:6 tests pass. Evidence:
  stage2-shared-host-admission.json. Browser diagnostics already serialize console
  access but may drop contended messages; not a stage4 panic-completion protocol.
  Host heap allocation still borrows State, and personality admission/ledgers,
  thread registry and executor concurrency remain unfinished.
- HostHeap now owns the allocation ledger and first-failure diagnostic under one
  mutex outside device State. Both CPU0 and APs use the same mask/allocate/free
  service; CPU0's IRQ callback prohibition is checked before entering it, with no
  callback or scheduling between that check and the local mask. Four-CPU
  run.WDdSF5vz passes1024 real foreign allocations including zero-size/alignment,
  contents and sticky first failure. Quiescent service destruction restores the
  heap exactly. Timed run.ZwA6Ro4G records about2.512ms per CPU for256 rounds,
  including barriers and deliberate layout failures; not isolated mutex cost.
  Native ARM owner-ledger run.YqlSgU0F and x86 CXX run.stSeGQEA pass. Evidence:
  stage2-host-heap.json. Personality owner Send contracts/ledgers, thread registry
  and executor synchronization remain next; full stage2 is still RED.
- Native file capabilities now share Arc<Mutex<FileStore>>; bootstrap imports
  still require exclusive Arc ownership. No unsafe Send/Sync assertion was added.
  Four-CPU run.AR9jNbRl exercises the exact store:1024 appends/8192 bytes, all
  records unique/intact, metadata visible after barriers and all Arc owners
  retired with exact heap restoration. Per-CPU intervals623440/622672/621792/
  623360 ticks at1GHz include barriers and metadata checks. Fifteen backend host
  tests pass; native ARM owner-ledger run.2hcPFGhL and x86 CXX run.co2foKo2 pass.
  Evidence: stage2-native-files.json. Runtime memory/VM ledgers still need owner
  transfer contracts and synchronization; wait-token Rc and scheduler registry
  were deliberately not changed to claim unsupported cross-CPU semantics.
- NativeMapping/NativePages now derive foreign addresses from authentic backing
  owners, without constructing byte slices or retaining redundant raw pointers.
  Production compilation requires both native owner types to be Send; no unsafe
  Send/Sync assertion was added. Four-CPU run.oNc3zDSO transfers1024 production
  NativeMapping owners to neighboring CPUs for unmap, retaining every backing
  until all CPUs fault on revoked addresses. Allocator restoration passes.
  Native ARM owner-ledger run.T7GqD6Dx and x86 CXX run.AQOR4b5n pass. Evidence:
  stage2-native-owner-transfer.json. NativePages still authenticates the current
  stack on destruction; Send does not grant backend/personality AP admission.
  Next: separate and lock Runtime's actual memory/VM ledgers, including combined
  futex pins, without holding locks across compare_park or another task switch.
- Runtime anonymous/VM ledgers now share one mutex; futex wait and wake pin both
  tracked kinds in one transaction and release locks before backend operations.
  Native ARM owner-ledger run.yNPFe0wN and x86 CXX run.WINd0v02 pass;25 runtime
  and15 backend host tests pass, including reentrant pin protection and cleanup.
  Evidence: stage2-runtime-memory-pins.json. These are sole-CPU native checks;
  complete stage2 remains RED and concurrent whole Runtime entry is not enabled.
- TCB identity registry now uses its own mutex and no descriptor/lifecycle State
  borrow. Four-CPU run.1AoZ4Hhf verifies1024 registrations, all peer lookups,
  duplicate address/task and capacity rejection, neighbor removal and empty
  retirement. Per-CPU256-round intervals1196592/1195744/1196224/1196416 ticks at
  1GHz include barriers/checks. ARM native owner-ledger run.TxnFxi45 and x86 CXX
  run.dun5UWQu pass;25 runtime host tests pass. Evidence: stage2-tcb-registry.json.
  No AP pthread execution is claimed. Next: executor queue synchronization and
  remaining native backend task/wait registries; whole Runtime admission remains
  sole-CPU, and the complete stage2 gate remains RED.
- Host-log retention correction:16 logs previously referenced inside reusable
  run.GO9wMidK were removed by source rsync --delete. Exact local copies were
  restored and every remote SHA-256 checked against the existing manifests.
  Their JSON references now point outside checkouts, to spark-2:
  /home/crab/Projects/AluminOS-smp-evidence/. Guest run directories are unchanged.
  Keep future raw host logs there; never inside a source synchronization target.
- Executor queue metadata now uses an acquire/release mutex after a local mask,
  with callbacks/notify/wait outside it. Non-Send owner captures remain owner-only;
  foreign transfer has an explicit payload/dependency contract, no blanket Send.
  Host red exits73 on simultaneous enqueue; ARM red run.20zEhwYr explicitly fails
  with frame stress timeout. Green run.D2mlIZZo executes/retires1024 captures only
  on CPU0, restores all capture allocations, and records about1.669ms per CPU for
  256 rounds including barriers.11 executor and9 compatibility host tests pass;
  x86 freestanding compilation and ARM owner-ledger run.zH7Hfmfn pass. Evidence:
  stage2-executor-metadata.json. This test never parks and counts notify only;
  IPI wake remains stage3/4. Full stage2 remains RED. Next: native task-name/wait
  registries and the remaining personality State/admission, then full-service
  guest evidence before proceeding to per-CPU scheduler acceptance.
- Backend WaitRegistry now holds Arc tokens under a mutex; native task names use
  a separate mutex. Neither lock survives scheduler entry. The Send compile red
  rejects old Rc ownership;16 backend tests pass after conversion. Four-CPU
  run.Pvlg36O8 verifies2048 token acquisitions, same-address shared identity,
  distinct replacement while stale wake owners remain retained, and exact heap
  restoration. ARM owner-ledger run.sMNovMB0 and x86 CXX run.mwrIErgX pass.
  Evidence: stage2-wait-identities.json. This is token lifetime evidence only;
  actual cross-CPU compare/register/park and IPI wake remain stage3/4 work.
  Next: protect the remaining personality descriptor/lifecycle State while
  preserving per-CPU reentry rejection, and exercise its actual memory/VM owner
  ledgers concurrently before accepting the complete stage2 service gate.
- Descriptor/lifecycle State now has a mutex. Separate per-CPU admission bits
  preserve same-CPU fatal reentry rejection while allowing other CPUs to wait
  for metadata. Guards are non-Send, bounded64 slots, and drop before the local
  IRQ mask. Kernel backend supplies authentic architecture CPU identity while
  retaining its sole-CPU context predicate. Legacy global-guard extraction in
  run.sbeqZlq5 fails the four-CPU gate; bitset run.D9m4LjZN passes256 rounds/CPU,
  peer independence, same-CPU/invalid-slot rejection and restoration.25 runtime
  and16 backend host tests pass, including fatal C reentry. ARM owner-ledger
  run.8lTfU3fE and x86 CXX run.X4ZJFCsU pass. Evidence:
  stage2-personality-admission.json. Actual concurrent personality memory/VM
  ledger exercise remains before complete stage2 acceptance; AP foreign entry
  still requires the real scheduler/personality work in stages3/4.
- Direct Runtime memory/VM-ledger stress now passes on four real CPUs with a
  memory-only native backend over authentic Frames/HostMappings/NativeMapping.
  It performs1024 anonymous allocations,1024 map/unmap,2048 protect, neighbor
  retirement, mismatch/wake-error pin cleanup and real State umask mutation.
  Every CPU faults1024 times after unmap before retained backing is released.
  Physical/heap availability restores. First probe run.TBm6yvFO had no final
  gate markers; full run.JqrsjHFa now passes the strengthened stage2 verifier,
  which also requires all registry/executor/file/surface/mask service markers.
  Evidence: stage2-complete-gate.json (with previous guest red/negative references).
 25 runtime,16 backend and2 verifier tests pass. This completes the focused
  technical gate for stage2, not ADR acceptance or production AP activation.
  Next: stage3 failing guest, per-CPU scheduler/Send admission and real cross-CPU
  compare/register/wake plus SGI idle wake; million-iteration latency evidence.
- Stage3 starts with a separate smp-scheduler image/gate. It uses the same ARM
  four-vCPU launch contract and initially runs bring-up only; the verifier must
  reject absence of scheduler execution and the million-wake/SGI/deadline markers.
  This separates stage3 red evidence from the now-green stage2 service image.
- Stage3 red retained: run.cbJcV9oC boots four CPUs, but smp-scheduler verifier
  rejects missing scheduler/million-wake evidence. Shared WaitDomain now uses a
  bounded locked registry of numeric IDs/CPU/generation/condition/outcome, with
  per-CPU wake epochs and notification after unlock. Scheduler/Core/Slot remain
  home-CPU-only; new_on_cpu integrates registration, wait arbitration, home-side
  timeout/result consumption and off-stack unregister. Slot teardown releases
  even never-started registration capacity.13 scheduler tests pass, including
  10000 publish/register races;3 SMP verifier and1 launch test pass. ARM
  owner-ledger run.tKMEH4RA and x86 CXX run.B5OgxJhC pass the sole-CPU path.
  Evidence: stage3-wait-domain.json. No actual secondary scheduler/idle/wake
  acceptance yet. Next: wire four local schedulers into the separate focused
  image, authenticated CpuHost mask/counter services and native Notify->SGI.
  Idle must snapshot epoch before run, mask/recheck, arm real deadline, WFI and
  restore its local mask. Use real PageStack/ProbeTls owners and verify TP/home
  identity and off-stack joins. Then a four-CPU handoff ring records1,000,000
  completed transfers and latency histogram, including wake-before-park races;
  fixed Send task handoff/admission must be tested before completing stage3.

- Stage3 four-dispatcher integration run.LIdCHSpY completes4096 receipts but the
  million verifier correctly stays red. Typed SendTask/TaskTransfer now carry
  actual stack/TLS/capture ownership from CPU0 to fixed home schedulers without
  publishing a scheduler pointer. run.8bxOnPG5 completes1,000,000 receipts,
  250,000 per CPU; all four execute real timer deadlines and service SGIs.
  TLS/home checks, off-stack joins and exact frame/heap restoration pass.
  Latency mean2670.296752ns, min528ns, max688816ns; count/sum/log2 histogram
  retained in stage3-million.json. This is an unpinned focused ARM4CPU/512MiB
  KVM run, not a browser or matched Linux benchmark. The strengthened verifier
  revalidates retained raw serial, requiring all CPU/IRQ counts and a complete
  histogram, without rerunning an unchanged passing guest. Stage3 technical
  gate is green; independent review remains pending. Next: stage4 red guest,
  actual personality affinity/foreign lifetimes, single-owner executor IPI wake,
  and explicit secondary-worker panic termination without wedging peers.

- Stage4 starts red in the separate smp-personality image. run.LuOwpDKV passes
  four-CPU timer/SGI bring-up but is rejected for missing actual pthread
  affinity/TLS/join, single-owner executor IPI, and secondary worker panic
  completion evidence. See stage4-red.json. This image does not rerun the
  already accepted million ring or invoke Ladybird. The next implementation
  must replace production singleton scheduler references with authenticated
  home-CPU access, reserve thread records through construction/publication,
  publish task/TCB metadata before remote runnable admission, and reap each
  completed task on its home CPU before shared registry retirement. No remote
  scheduler pointer dereference or arbitrary numeric-pointer Send assertion.

- Production personality_threads record owners now use explicit slot leases.
  Construction reserves capacity before allocation; edits keep copy-only
  TCB/task/stack/TP metadata visible and cannot expose a false free slot. Locks
  end before Host/scheduler/helper calls and owner disposal. Initial metadata
  uses a separate mutex; current-task lookup copies only the matching view.
  run.WtvNHMvI first passes the four-CPU policy probe; final run.n8VEn4d1 adds
  timings and atomic metadata snapshots:256 rounds/CPU,1024 reservations/edits,
  no reuse while leased, peer metadata visible, all owners retired. Elapsed
  ticks at1GHz:2349360/12350688/12353008/12351264, including barriers and the
  secondaries' initial wait for CPU0 to finish bring-up; not mutex latency.
 18 backend/helper host tests pass, including4000 concurrent host reservations.
  ARM owner-ledger run.1uaA7XXO compiles the modified adapter and passes with the
  unchanged candidate; it does not execute foreign pthreads. x86 CXX
  run.uUJLCQZS passes its existing sole-CPU path (different thread adapter).
  Evidence: stage4-thread-records.json. The complete stage4 gate remains RED.
  Next: authentic home-CPU scheduler access and reservation-to-runnable
  publication, then real unchanged mlibc foreign task entry and home-side reap.

- Homes now publishes permanent pinned schedulers by authenticated CPU and only
  exposes current-home references; peer CPUs receive copied SpawnTarget. It
  rejects missing/unsupported homes and replacement. Scheduler remains !Send/
  !Sync. Focused run.9vT7yuoW uses real home lookups on4096 task receipts, checks
  home/TLS/current identity, timer deadlines, IPI idle wake and off-stack joins.
  Scheduler metadata is permanently retained here; this is not complete fixture
  heap reclamation.14 host scheduler tests pass including concurrent home lookup.
  Native Services and personality thread Backend now store Access, selecting
  Local or Homes at construction; all scheduler calls resolve the current home.
  Existing production call sites still select Local, preserving admission.
  ARM owner-ledger run.fKrDzflQ and x86 CXX run.qdliMoPB pass with that interface.
  Evidence: stage4-home-schedulers.json. Full stage4 remains RED. Next: reserve
  fixed worker home at construction, publish immutable TCB/stack/TP and task
  identity before enqueueing a Send ownership package, drain on the home CPU,
  and reap there. Metadata must describe queued-live tasks before runnable
  admission, without requiring a JoinHandle to exist before home-side spawn.
  AP dispatchers need authentic retained stack admission and the same native
  Services/Runtime hooks before any unchanged mlibc foreign entry is enabled.

- Homes now owns a bounded preallocated FIFO of TaskTransfer per CPU, qualified
  by its installed schedulers' exact shared WaitDomain. submit validates target,
  retains owners on rejection, unlocks before release epoch/SGI; take only uses
  authentic current CPU. run.UiEO14kU transfers4 packages (3 remote), executes
  4096 real receipts through home lookup and joins owners.14 host tests include
  wrong-target/full rejection, FIFO, exact epochs and empty retirement.
  Native pthread Backend now assigns prepared children fixed homes2/3, builds
  qualified Send foreign packages, publishes TCB/task/queued-live metadata before
  enqueue, and has home-only drain_ready plus home-filtered reap. Never-started
  rejection has a distinct registry cleanup API; accepted handoff failures are
  explicit terminal failures, not silent owner loss. Existing production callers
  remain Local. ARM owner-ledger run.EjImLIlY and x86 CXX run.bliDRCp6 pass their
  Local paths; actual AP foreign execution is still absent. Evidence:
  stage4-ready-handoff.json. No full browser run. Next critical integration:
  separate retained secondary admission/dispatch from the terminal test-only SMP
  exercise, keep Host/device ownership on CPU0, admit authentic per-CPU dispatcher
  stacks and hooks, and exercise unchanged mlibc entry/TLS/exit through the real
  thread Backend before any full-browser run. Current main exits at test-smp
  before BootstrapHost exists; merely changing the personality context predicate
  cannot enable the required native service path safely.

- Real Host SMP admission is now split: prepare captures retained roots and
  authenticated MP/ACPI/GIC resources before Host construction without starting
  APs. After BootstrapHost consumes Active/Runtime, start_host retains CPU0's
  original vectors/device Runtime and releases APs on their own stacks/GIC/timer.
  Mapping changes freeze during join; WORK release opens actual shared Host calls
  only after all APs acknowledge. SGI1 stays enabled in the primary handler.
  New smp-host red run.yXm5kn5b lacks Host evidence; first native run.VFMEWpCX
  times out on work/IRQ accounting. The corrected gate separates primary self
  delivery from later AP notification (identical SGIs may coalesce) and waits
  for GICR RWP on enable. Green run.DDcf402s passes64 rounds per CPU:256 actual
  Host map/unmap,512 protect, local masks, returned contents and exact physical
  availability restoration. CPU0 dispatch remains operational throughout.
  Per-CPU whole workload ns:4274416/4274112/4274320/4272112, including barriers.
  Stage2 memory/fault regression run.0sIL01fb and existing one-CPU input/device
  IRQ regression run.kr73X3ee pass. Five SMP verifier tests and launch test pass;
  source policy passes. Evidence: stage4-native-host.json. Full stage4 remains
  RED. Next: retain four actual native schedulers on this Host-compatible path,
  qualify current-CPU/dispatcher-stack admission, and run unchanged mlibc foreign
  entry/TLS/exit through the real pthread adapter. Existing browser mapping_stack
  deliberately rejects dispatcher identity; it cannot simply be reused for AP
  drain/reap. Native callback selection now excludes old terminal fixtures when
  a real Host entry is installed, so combined feature images will not wait on an
  unrelated legacy fixture barrier.

- Real Host schedulers: RED run.qJaz0OCT lacks dispatch evidence; GREEN
  run.tiFIu9ks completes1024 cross-CPU receipts,256 per home, using production
  ClockIrq, Homes and WaitDomain. Current home/TP and dispatcher restoration
  checked; four actual task stacks/TLS joined, physical availability restored.
  Five verifier tests and source policy pass; ARM owner-ledger and x86 threads
  regressions pass. See stage4-host-schedulers.json. No foreign or idle acceptance.
  Next: authenticate retained AP dispatcher stack extent and actual scheduler
  identity, then exercise unchanged mlibc pthread entry/TLS/exit on CPU2/3 with
  owner CPU1. The immutable candidate does not export os_runtime_mutex_smoke;
  do not rebuild its entry archive to add it. A focused personality test caller
  must use actual pinned libc ABI while leaving all candidate archives intact.

- Actual foreign pthread gate GREEN (run.UzVsADGh), after RED run.X8xTaDB4:
  immutable76-archive candidate,4CPU8GiB; initial runtime/constructors onCPU1,
  public libc pthread_create/join on2/3, distinct TLS/identities and128 yields
  per worker, four home-side native reaps. Retained16MiB AP dispatcher stacks
  are authenticated by CPU/readiness/SP/zeroTP plus actual scheduler dispatcher
  identity; existing mapping-stack admission is preserved. Focused image never
  calls browser entry. See stage4-foreign-pthreads.json for failed attempts and
  final acceptance. Next: real Host WFI/deadline/epoch idle integration and
  parked single-consumer executor wake, then explicit secondary worker panic.

- Foreign lifecycle follow-up: reap could edit a record while another CPU held
  its construction/publication lease. Natural Busy reproduced; a missing test
  hook was caught by the checkpoint count. Correctly connected controlled RED
  run.sK0ZbELL fails Busy; GREEN run.F0Mgyf7F skips all four held parent leases
  and completes real pthread/TLS/home/native-join checks. Only installed home
  JoinHandles are reap candidates. Stage4 executor wake/panic remain next.

- Shared ExecutorWake and real Host AP idle: red run.R5FREZsy lacks executor
  evidence; green run.Kph3JI2R executes/retires64 FIFO captures onCPU1 from
  genuine pthreads onCPU2/3, recording65 WFI entries and64 SGI-observed returns
  before joins. Single-CPU ARM owner-ledger run.7SJ371vu passes. See
  stage4-executor-idle.json. CPU0 device polling remains; worker panic and
  complete browser ownership integration are still required for stage4.

- Owned secondary Rust panic: red run.RpDyF0AW lacks the gate; first integration
  run.5bH3NMC1 times out after primary-only admission rejects the AP. Corrected
  run.RVanwqtn passes; final run.rhibMLqY additionally checks genuine pthread_join
  outcomes42,0,0,0. CPU3 schedules during CPU2 destruction; CPU1 executor and
  CPU0 supervision finish. No foreign frames unwind. See stage4-worker-panic.json.
  Full BrowserOwner/device affinity integration is the remaining stage4 work;
  the owned Rust scope does not qualify arbitrary Ladybird panic recovery.

- Production integration decision: keep engine/UI/device owner onCPU0 and assign
  existing child pthreads toCPU1/2/3. This preserves the working native device
  authority without an IPC/device request protocol. Focused ownerCPU1 remains
  an AP wake fixture. Before stage5, construct real BrowserOwner/device state
  with Homes in a focused guest, audit all direct initial-scheduler accesses,
  and test authentic AP dispatcher drain/reap plus executor notifications.

- Production placement code and host tests pass; previous actual AP-owner gate
  still passes in run.34fDTtS3. New real BrowserOwner focused image is RED in
  run.mSNjGX8A: owner-ledger passes but SMP execution is absent. Next connect
  authenticated Homes/current-home access and AP dispatch/reap to browser_guest,
  then exercise production1/2/3 actual pthreads and the actual owner's executor
  before any engine entry. Evidence: stage4-browser-owner.json.

- Actual browser path now receives Homes and resolves its current scheduler;
  AP dispatchers drain/reap native children, CPU0 retains all device authority.
  run.9TS2Kg1h passes real owner/pthreads/executor with primary polling. New
  primary-idle RED run.9zcBRzsO is corrected by run.LubO4Fa0:65 WFI entries and
  64 SGI-observed returns before joins,64 captures and four reaps. Local regression
  run.nsydQ26W and AP fixture run.6l2ipqF1 pass. Next audit the immutable foreign
  capture/worker scope and add explicit full-browser SMP cases/pinning before
  Google4. No full browser run or benchmark has been made.

Public pthread synchronization gate: RED run.lMUAvsWT rejects missing evidence;
GREEN run.AaZ3hzDM completes1024 ordered mutex/condition transfers and2095 actual
condition waits, followed by64 owner captures,69 WFI entries and64 SGI returns.
AP-owner/owned-panic regression run.AytHcC3p passes with the same new probe.
Seven SMP verifier tests and source policy pass; unsafe budget is unchanged.
See stage4-pthread-sync.json. Full Google4 run is the next acceptance gate.

Stage5 manual guest acceptance: run.vFgvm3FO,4CPU8GiB pinned5/6/7/8:9, same
immutable candidate. Consent reject/search aluminos/images/results/scroll inspected;
32 QMP input ACKs and five compact PNG captures retained in stage5-google/.
Host-signal stop after inspection; raw diagnostic correctly remains unverified.
Comparison HTTPS server restored after run. Stage6 scores remain outstanding.

Stage6 setup: explicit Linux4 profile uses the identical owned-child pre-cont
pinning helper, same QEMU hash and5/6/7/8:9 cores; guest reports4 CPUs,7919MiB,
zero swap. Stock multiprocess binaries retain their pre-reboot hashes. Old
fixture certificate expiry and log-directory reuse were diagnosed before scored
work; fresh certificate from native Speedometer test build retains TLS checks.
Actual viewport960x668,DPR1 inspected. Official Linux4 measurement started once
with physical QMP input; compact setup in linux4-setup.json. Native4/1 outstanding.
The flat guest-PC recorder accepts authenticated affinity evidence to cover all
four actual vCPU threads; old single-core capture behavior remains supported.

Console overlap: controlled real mlibc write RED run.HUtDnHx8 exits the guest;
GREEN run.IsPOfoVq returns stdout and completes64captures/4joins. Independent
recheck found the same fatal-on-busy pattern in stage logging; shared mandatory
foreground_console now covers both stdout/stages, while emergency diagnostics
stay try-only. Final run.k2ULjbrT passes; lexical budget unchanged. See
stage4-console.json. Production panic and service ownership remain open.

Native HTTP BrowserOwner composition: build run.RliJENeG succeeds, then orderly
shutdown RED/GREEN in stage4-owner-http-shutdown.json verifies queued capture
teardown and remaining source retirement separately from CPU2 worker join.
No foreign response callbacks run in this probe. Next gate must exercise actual
HTTPS request/completion delivery through BrowserOwner and retained native leases;
production failure handling and decoder ownership remain open. No new full-browser
or Speedometer run was used for these prerequisites.

Actual BrowserOwner HTTP gate now passes: stage4-owner-http-delivery.json retains
RED missing Body callback despite real GET/200 and GREEN exact nonce response,
CPU0/mask0 callbacks, retained headers across nested Body, orderly retirement and
CPU2 join0. Independent raw audit confirmed all recorded hashes. Rust fixture
callbacks qualify the production native adapter, not the C++ consumer. Next:
real panic in this same production task/Channel path with owner failure delivery
and peer progress, then full-browser acceptance; decoder remains unresolved.

CPU2 HTTP candidate: independently inspected Google passes in run.2obaufFn,
32 QMP input ACKs and five retained PNGs in stage5-google-http/. Actual C++ browser
consumer/render/input is exercised, not only fixture callbacks. Native HTTP worker
panic/owner terminal42 gate independently accepted in stage4-owner-http-panic.json.
Decoder adapter direction now has a separate ADR0119 draft over public plugin
installation; original frozen archives remain unchanged.

First new Speedometer4 attempt run.7DTxU9vV hit the660s harness bound with no
result. It continued HTTP/test work and retained known Inferno exceptions also
present in the earlier successful run. No score inferred. Compact failed-attempt
and480s partial profile are in stage6-http-timeout/. A1200s observation-budget
repeat uses the identical workload and OS implementation; bounded profile helper
now permits1200s captures. This is completion of a failed measurement, not a score
selection or claimed performance improvement.

2026-10-29 HTTP checkpoint completed: native4=31.27 (480 steps), native1=30.67
(480 steps after same-guest physical reload). The native1 initial white page is an
open defect; not no-regression acceptance. Linux4 prior result30.20 is retained,
not rerun. No promotion. Evidence stage6-http-native4/ and stage6-http-native1/;
Linux comparison VM resumed after native guests exited.

ADR0119 design review permits bounded implementation. Separate personality
Decode/Endpoint objects compile with the frozen C++ ABI and unchanged archives.
Focused actual pthread PNG/owner-after-join gate: RED failures=1 (only wrong
home CPU2); GREEN failures=0 with creator-bound one-spawn home CPU3. Same three
C++ objects in both guests; stage4-codec-payload.json retains hashes. This is not
public plugin/Promise/executor integration or full decoder acceptance. Remaining:
worker/owner lifetime integration, nested retirement, all-format/malformed/animated
fixtures, bounded capacity/cancel/shutdown, independent raw review, cold-load
regression diagnosis, then affected Google/final matched benchmark gates.

2026-10-29 user correction: four-vCPU acceptance is not a four-CPU OS limit.
Pause further decoder integration while generalizing production topology and
placement across the current diff. Inventory: arch SMP admission/stacks, IRQ
locals, native panic boundaries, scheduler composition ready/finished masks,
personality Placement and native network/HTTP home authority. Keep explicit
four-party fixtures separate. Required next gate: focused1/2/3/4/8CPU boot/task
execution, including single-CPU shared-home fallback; no browser benchmark runs
until these mechanisms pass. ADR0115/0117 record this correction.

Topology prerequisite checkpoint: actual1/2/3/4/8CPU boot/timer/SGI guests pass
on spark-3, with an old-code2CPU rejection retained in stage1-topology.json.
Shared placement host tests and xtask verifier tests pass; architecture source
policy passes. Independent audit accepts reviewed core/two-CPU evidence only.
Still open: generic scheduler composition, selected-home device/HTTP authority,
non-four task/memory stress and production shared-home fallback. Do not interpret
this boot matrix as completion of the topology correction.

Selected-home device/HTTP gate: stage4-selected-home.json retains old-code RED
and full native HTTPS/Manager/cancel/panic GREEN on CPU3. Authority audit found
no blocker; corrected panic peer label0/1/2 is not retroactively attributed to
old raw output. Bootstrap authority remains revoked including selected home0;
home0 is not guest-qualified yet.

Generic runtime extracted into smp_runtime.rs with discovered-count domain/masks
and application HomeService hooks. Current browser-owner regression is RED:
stage4-runtime-extraction-red.json. Primary dispatcher now calls reap but has no
authenticated mapping stack (Denied at browser_guest::smp_reap). Do not bypass
admission, fabricate boot stack bounds, or declare shared-home support complete.
Next: actual owned-stack primary service/retirement context, then focused
non-four runtime/task/memory guest gates. Extraction compiles but is not accepted.

Primary mapping-stack RED resolved in stage4-primary-stack.json: allocate retained
CPU0 dispatcher pages too; move the nonreturning dispatch loop to that real
stack before first task. Initial attempt incorrectly assumed bootstrap TP0;
diagnostic guest observed inherited0x1de7ec7edbadc0de. Scheduler pristine-dispatch
state now authenticates the transition before replacing inherited TP with native0.
Four-CPU production owner guest passes pthread/executor/HTTP/panic gates. Hosted
scheduler tests and source policy pass. Next remains a dedicated no-browser
native runtime/task/memory image across1/2/3/4/8, including two tasks sharing
one CPU, fixed-home identity, wait/wake, ownership retirement and idle/IPI.

Generic native runtime matrix completed: stage4-runtime-topology.json records
1/2/3/4/8CPU, two actual Send tasks/home,128turns/task, CPU/task identity, dispatcher
stack/TP restoration, home-side capture destruction/joins and restored backing.
Independent audit verified all raw results and the topology-only negative gate.
Package transfers include same-home submissions; turns are not latency samples.

Retirement supplement stage2-retirement-topology.json adds32live-read and
32post-unmap TranslationFault observations per CPU for1/2/3/4/8. Physical pages
and VA non-reuse remain protected through every ACK. This checks one address
per mapping after concurrent tasks have joined, not concurrent remap races or
all pages. Production browser/device-home0, full frozen codec plugin lifecycle,
one-CPU cold navigation and final matched measurements remain open.

Codec Plugin hook-queue prerequisite: new owner Promise registry and distinct
worker state compile against the frozen ABI. Old one-PNG gate is rejected;
first lifecycle guest passes eight-slot retention, nested poll, malformed and
oversized rejection, close of ready deliveries and owner result after join.
Independent source review found no ownership blocker in this narrow path, but
found final notify precedes frozen Thread::Exited. Corrected retirement joins
after action completion and full owner drain instead of awaiting another wake.
Corrected candidate run-1793266098118449585-1348797 passes the focused guest. Evidence in
stage4-codec-plugin.json; no production install/executor claim. Next: actual
nested dispatch/destructor reentry, queued/working cancellation, multiple formats,
reserved executor/source wake and public plugin install, then shared CPU service
and final browser acceptance gates.

HTTP final-notification correction completed: all three terminal paths now
release-publish finished before notifying owner. stage4-http-terminal-publication.json
retains deterministic boundary RED and corrected GREEN on the actual owned
worker failure path; other exit paths have the same source ordering. This is
not a statistical lost-wake benchmark.35xtask tests and source policy pass.
Proceed with ADR0119 native executor/source integration; reserve eight codec
slots and preserve owner-only Promise/capture construction.

Codec native executor prerequisite passes in stage4-codec-executor.json:
owner-only active poll hook, eight additional native reservations, worker
notify_source and owner-local capture adoption.32decodes produce32remote
notifications/30waits/3WFI/3SGI in this run. Source audit finds no blocker.
Next: nested dispatch/destructor reentry, queued/working cancellation and
multi-format coverage, deterministic park/wake, then public installer wiring.
Production/default images still reject experimental object selection.

Reentry gate completed in stage4-codec-reentry.json: actual nested resolution
keeps the outer bitmap valid; final Promise callback destruction rejects a ninth
admission while eight slots remain reserved, then dispatches a peer. A separately
pinned ACK-before-clear mutant fails the exact admission assertion before guest
timeout. Correct ordering passes explicit stderr markers and the full owner gate.
Selected-codec harness now requires reentry markers.36host tests/source policy
pass. Next remains queued/working cancellation, formats, deterministic wake and
public install; no final browser rerun yet.

Format fixture preparation: frozen Tests/LibGfx/TestImageDecoder.cpp on spark2
provides independent expected values. jpg/cmyk-no-adobe-marker.jpg:10x10, pixels
(8,1)=(44,184,97),(1,8)=(184,44,97),(9,9)=(24,24,194).
webp/semi-transparent-pixel.webp:1x1 unpremultiplied RGBA(255,255,255,128).
gif/download-animation.gif: animated, loop_count0, frame1duration400ms.
Use copied/hash-pinned test payloads from the frozen source tree without changing
its archives; validate through actual worker/owner plugin path, not a local test.

Deterministic codec cancellation gate completed: stage4-codec-cancel.json
retains a queued-cancellation-check mutant with8decode calls/0skipped/TESTFAIL
and correct2calls/6skipped/1callback/joined/fullPASS. Second job is Working in
the wrapper before Gfx entry; no mid-decoder interruption claim. Final close
uses owner hook queue after detach; production executor shutdown remains open.
36host tests and source policy pass. Next: frozen JPEG/WebP/animation fixtures,
then public install and remaining production lifecycle/topology acceptance.

Frozen format gate completed: stage4-codec-formats.json records JPEG577/WebP38/
GIF4542-byte original fixtures through the same worker/actual executor. Negative
OS metadata transfer mutant fails only GIF; correct transfer passes all three
and prior lifecycle gates.36host tests/source policy pass. Next concrete work:
separately linked public ImageCodecPlugin::install wrapper, effective ELF proof
and focused public API decode/shutdown before selecting any full-browser image.

Authoritative scope reset after user clarification: stop decoder-plugin work.
Prototype directory and all kernel/xtask integration removed; historical raw
snapshots retained, ADR0119 withdrawn. No codec gate counts toward acceptance.
Next: run the unchanged browser through the actual generic SMP interfaces,
qualify shared-home OS services, resolve first-navigation defect, then final
Google and matched4/4/1Speedometer. Record owner-local application work honestly.

## Shared-home focused qualification (2026-10-29)

`stage4-browser-shared.json` retains one-CPU native SMP runtime qualification
and same-source four-CPU regression, using unchanged browser/dependency archives.
Both focused guests pass. This adds evidence for real public pthread TLS,
mutex/condition, executor delivery/retirement and native HTTP device ownership
on CPU0. It does not replace final Google or matched Speedometer acceptance.
The new `browser-speedometer-smp-single` profile uses that same composition;
the previous local-Manager one-CPU score is not its result. Source audit found
no blocking findings; final runtime/completion audit remains pending.

## Independent completion gaps (2026-10-29)

The independent auditor confirmed current shared1/fourCPU raw PASS results and
identified these remaining acceptance tasks: final applicable ARM1CPU image
inventory/sweep after runtime changes; final current-source Google4 and matched
Speedometer4/4/1; current manifest/revision and actual stock Linux multiprocess
provenance; presentation contention measurement; final unsafe/source-policy
record and independent ADR/architecture disposition. Million-wake evidence
already exists (publication-to-receipt latency, unpinned); compare later changes
to its wait/wake paths before deciding whether another run is necessary.
Arbitrary foreign or masked panic remains fail-stop and is not covered by the
owned Rust HTTP worker unwind/join42 proof. Withdrawn codec work is not an
acceptance obligation.

## Final regression and Google checkpoint (2026-10-29)

Applicable default ARM one-CPU inventory and explicit browser/memory/owner-ledger
cases pass; see final-onecpu-inventory.json. Late wait/wake changes justify the
retained fresh million-wake run: zero losses, mean2876.571264ns, unpinned focused
guest (final-million.json). Host workspace/separate/supplement checks are complete.
Final current-runtime Google4 consent rejection/search/images/scroll is manually
accepted with inspected captures in stage5-final-google/acceptance.json.
Current shared-runtime native1 completed cold without reload at31.48runs/min;
current native4 is running. Existing Linux4=30.20 retains stock multiprocess
provenance and identical QEMU/CPU/memory/pinning; verify that evidence against the
final native configuration before deciding whether a rerun is justified.

Presentation-specific contention is not isolated by the existing shared-service
measurements. ADR0116 records this limitation; no extra fixture or kernel
instrumentation was implemented. Frozen browser image work remains owner-local,
as explicitly directed by the user. Generic foreign/masked panic remains fail-stop.
