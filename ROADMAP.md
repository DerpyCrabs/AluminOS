> SMP scope correction (2026-10-29): the experimental ImageCodec replacement
> is withdrawn. Preserve frozen Ladybird execution semantics; qualify the OS's
> ability to run existing pthreads, not newly introduced browser parallelism.
> ADR0119 and codec-* evidence below are historical, not active acceptance gates.

# AluminOS roadmap

## Active work (2026-10-31)

Three ARM-only tracks are implementing the Ladybird/EffectWeb shell,
derp-media-server app integration, and QEMU driver/correctness/performance work.
The [integration plan](docs/08-parallel-arm-integration.md) defines runner and
source ownership and acceptance evidence. These outcomes remain open; the
historical results below do not establish completion of this request.

ARM SMP acceptance is complete within the user-corrected OS-only scope; see
[the acceptance record](tests/runtime-performance/smp/ACCEPTANCE.md). CPU count comes from authenticated boot
topology; fixed affinity is selected at spawn through caller policy, not encoded
as service CPU numbers. The browser composition keeps its owner on the bootstrap
CPU and selects worker homes from the available set. Its four-CPU fixture chooses
HTTP home2; a separate native HTTPS/Manager gate now passes on selected home3.
RuntimeDevice and TLS capabilities bind to the selected home. Requests and replies
move as owned typed values; no serialized IPC or daemon was added.
Web callbacks and all task/microtask ordering remain on the engine owner.
Frozen Ladybird/dependency archives, mlibc and the official benchmark stay unchanged.

The generic native runtime has no browser service policy. Application hooks
handle admission and retirement; the runtime owns schedulers, per-CPU idle and
IPI wake. Both bootstrap and secondary dispatchers use actual retained stack
leases. [The primary-stack gate](tests/runtime-performance/smp/stage4-primary-stack.json)
and [runtime topology matrix](tests/runtime-performance/smp/stage4-runtime-topology.json)
pass on spark-3:1/2/3/4/8CPU, two Send tasks per CPU, fixed home/task identity,
wait/wake ring, real Host mapping operations, home-side joins and restored backing.
[The retirement supplement](tests/runtime-performance/smp/stage2-retirement-topology.json)
adds32live-read/32post-unmap translation-fault observations on every CPU in that
matrix, retaining backing until all acknowledgements. It checks one address per
mapping in a phase without competing remaps. These supplemental gates do not
establish full browser or final SMP acceptance.

The production BrowserOwner adapter has focused red-green evidence for real
HTTPS delivery, retained buffers across nested callbacks and orderly teardown:
[delivery](tests/runtime-performance/smp/stage4-owner-http-delivery.json),
[shutdown](tests/runtime-performance/smp/stage4-owner-http-shutdown.json).
Its executor reserves160 of1024 capture slots for native completions, including
active callbacks/destructors; ordinary capacity is864. The sole owner constructs
foreign descriptors and releases each Supervisor lease after its callback ends.
These gates use authentic Rust fixture callbacks, not the C++ browser consumer.

The production native HTTP task also passes a focused real-panic gate:
[panic evidence](tests/runtime-performance/smp/stage4-owner-http-panic.json).
The live Manager prerequisite is checked outside the recovery boundary. Engine
and FixedNet are destroyed before owner failure delivery; CPU0 owner polling and
CPU1/3 dispatchers progress during unwind, and CPU2 joins with42. The failed NIC
is quarantined. General foreign/masked panic recovery and component restart are
not claimed; independent final raw review accepts this native task gate.

The earlier prerequisites and their negative controls remain under
[the SMP plan](tests/runtime-performance/smp/PLAN.md): per-CPU timers/SGIs,
shared allocation/mapping and broadcast TLB retirement, one million cross-CPU
wakes, actual public pthread TLS/mutex/condition/join, native device ownership,
Manager cancellation/failure, source wake race and nested executor reservations.
Console contention is independently closed in
[the audit](audits/2026-10-28-smp-review.md).

The final current-runtime C++ browser passes Google HTTPS consent rejection,
search, image display and scrolling; inspected captures and exact inputs are in
[the final Google gate](tests/runtime-performance/smp/stage5-final-google/acceptance.json).
The applicable one-CPU ARM image inventory and the late wait/wake regression are
complete: [inventory](tests/runtime-performance/smp/final-onecpu-inventory.json),
[million-wake result](tests/runtime-performance/smp/final-million.json).
Current shared-runtime one-CPU Speedometer completed its first cold navigation
without reload at31.48runs/min. Final four-CPU measurement completed480steps at30.99runs/min; Linux4 is30.20.
Four CPUs trail the31.48 one-CPU control, so no default artifact is promoted.
Historical results remain in [the comparison](tests/runtime-performance/smp/comparison.md).
No default artifact promotion is authorized.

Frozen ImageCodec remains owner-local. The user explicitly excludes adding browser
parallelism; ADR0119 is withdrawn and decoder replacement is not an acceptance
obligation. The independently reviewed native HTTP worker boundary addresses the
production HTTP portions of ARCH-SMP-001/003. Arbitrary foreign/masked panic remains
fail-stop; full component restart is separate work. The final source audit found
no new blocking implementation defects and records the remaining qualifications.

Active SMP work: ARM virt/KVM on spark-3; x86 remains single-CPU.
The six ordered gates are in [the SMP plan](tests/runtime-performance/smp/PLAN.md).
[ADR0115](adr/0115-arm-smp-scheduler.md), [ADR0116](adr/0116-smp-memory-ordering.md),
[ADR0117](adr/0117-native-thread-affinity.md) and
[ADR0118](adr/0118-native-service-worker-ownership.md) have independent source review;
final evidence reconciliation is recorded in the acceptance record. Presentation-specific contention
under the shared mapping lock is not isolated in the existing service measurements.

The complete stage2 technical guest gate passes on spark-3 (run.JqrsjHFa).
Shared frame/table/heap/surface services, per-CPU IRQ tokens, file store, TCB and
wait-identity registries and executor metadata have explicit exclusion. Actual
personality Runtime owner ledgers and State are exercised concurrently by a
memory-only backend over authentic native memory services. Across the primary
and personality loops, each CPU observes2048 revoked-view faults, plus64 primary
block-interior/tail faults; physical and transient heap ownership restores.
Compact red/green evidence and lock/service timings are retained in
stage2-complete-gate.json and its linked records. Unsupported scheduler operations
in the focused backend fail explicitly; no simulated park/wake is counted.

Focused stage3 also passes (run.8bxOnPG5): four home-CPU schedulers, typed Send
task/stack/TLS transfer, real timer deadlines, SGI idle wake and off-stack joins.
The ring completes1,000,000 receipts with zero losses; mean publication-to-receipt
latency2670.296752ns, min528ns, max688816ns (unpinned focused guest, not isolated
IPI cost). Per-CPU counters and histogram are in stage3-million.json.

Stage4 now has a real Host-compatible secondary admission path: CPU0 retains
its device Runtime/vectors while APs use shared mask/counter/mapping services.
Focused smp-host passes256 map/unmap and512 protect operations on four CPUs,
with physical backing restored and primary device dispatch still operational.
See stage4-native-host.json; that focused image itself does not execute foreign
pthreads. Later stage4 records above qualify actual pthread execution.

The six-stage ARM SMP acceptance is complete in the linked acceptance record.
Frozen decoder execution remains owner-local under the user correction; ADR0119
is withdrawn. Native4=30.99 trails native1=31.48, while Linux4=30.20. No default
artifact promotion. x86 stays single-CPU. Broader OS milestones and general
component restart are not implied by this scoped completion.


Current goal: genuine native Ladybird on ARM/KVM renders correctly, opens Google
over real HTTPS, performs a search and completes a pinned official Speedometer
run with retained results/configuration. Host-served HTTPS and the historical
x86 desktop interaction are prerequisites, not current browser acceptance.
Targets remain aarch64 QEMU virt/KVM and preserved x86-64 QEMU q35/TCG.
Development, builds and tests may use spark-1, spark-2 and spark-3 in isolated
work directories, preserving existing personal services. No real hardware in this phase.

Accepted OS/interface-only milestone (2026-10-28): genuine native ARM/KVM
Ladybird completes official Speedometer2.0 at **31.47 runs/minute**, exceeding
the retained Linux30.49 reference by3.21%. Run.hILEMg3B: 1vCPU/8GiB, CPU5,
10 iterations/16 suites/480 steps,960 finite nonnegative timings, actual final
render inspected. Both platforms retain30 known Inferno exceptions; historical
Linux affinity and platform libraries differ, so this is a completed reference
comparison, not a clean compatibility pass or isolated kernel speedup claim.
The accepted candidate is osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c.
Its OS libc memory interface exposes supported builtin semantics to unchanged
raster consumers; no Ladybird or benchmark source changes. Same-candidate real
Google HTTPS consent/search/results/scroll accepted in run.VXj8pywh with32
acknowledged QMP input batches and inspected guest captures. First Google
attempt run.2XBk7Sce expired before interaction; retained separately. Google
was manually stopped after acceptance; its raw harness remains unverified.
Compact evidence/configuration: tests/runtime-performance/memory-interface/.
Raw logs remain remote/ignored. Linux comparison VM affinity, HTTPS fixture and
visible browser service restored. No repeated benchmark or default artifact
promotion. Remaining work: normal pinned-recipe rollout of the accepted interface,
known browser compatibility gaps and broader subsystem quality as separately
scoped work; do not infer a need for more benchmark tuning from this milestone.

Historical investigation chronology follows; earlier pending/unmet statements
apply to their individual checkpoints, superseded by the accepted result above.

Latest OS-only investigation (2026-10-28): run.uZCotbrm completes a diagnostic
Speedometer2.0 run at29.42, all480steps, with actual final render inspected.
37,461 hardware-cycle samples all resolve on CPU5. A separately outlined idle
wait (counter reads verified inside its final linked body) accounts for46.62%
of weighted cycles. Excluding only that symbol, rpmalloc is7.74%, memcpy3.80%,
and all OS/Rust4.16%. Remaining samples still include unscored cleanup and other
waits; this is not a scored-phase profile or a new production score. The first
instrumentation run.uMrwHyyt still called a shared clock specialization and was
stopped without completion; retained separately. Evidence and analyzer:
tests/runtime-performance/pc-profile/evidence/{idle-failed01,idle02}/.
The range-based copy experiment passes the full Spark1 guard/overlap matrix but
has unaligned and medium-size regressions; not activated. See ranges-copy/.
Next allocator screening compares pinned jemalloc5.3.0 bitmap slabs/contiguous
thread caches with rpmalloc. Larger allocation-only working sets favor jemalloc,
but payload-touch cells regress. The separate16..1024-byte small-object matrix
passes32processes/96samples and favors jemalloc in all16 median cells, including
payload-touch ratios1.14..1.98. This justifies a native-port investigation, not
activation. Both matrices retain exact sources, pins and raw evidence under
tests/runtime-performance/allocator/jemalloc-screen01/. No default promotion.

Private jemalloc platform scaffold now compiles on Spark2: attempts06/07 each
compile64 translation units, pass private-symbol/header-dependency checks and
produce byte-identical archives. Evidence: allocator/jemalloc-native-compile01/;
source: toolchains/cxx/libc-jemalloc/. Parent inspected the page/service adapters
and dependency reports. This is not native execution or allocator acceptance.
The deliberately incomplete ELF link omits runtime services/compiler-rt; its118
unresolved symbols are not evidence of118 missing OS features. Integration must
use the real native link recipe, without stubs. Whole-owned extents use upstream
no-coalescing/no-retain behavior; eager zeroing and exact release remain required.
The initial port also disables cache-oblivious allocation and uses immediate
decay, unlike the Linux screening configuration. Screening gains therefore
cannot be transferred to this port without fresh measurements. Next private
acceptance: actual early initialization, allocation content/alignment, exact
reclamation and worker/TLS cleanup. Existing whole-window profiles do not conclusively explain the remaining
end-to-end gap. User reaffirmed performance delivery as the target. Native
integration is now underway: private run.Aas8qN0K reaches allocation checks but
fails oversized-realloc errno expectations; the libc facade now normalizes
failures while preserving the old allocation. run.g4zeJBOs passes further through
worker creation/late frees and reaches the final release check, which incorrectly
required metadata growth to be zero. The corrected check measures the large
allocation's actual backing reduction. Failed runs remain separate. Public
candidate osjepublic04 rebuilds all50 facade consumers and the bridge, includes
public API plus private lifecycle probes, and is awaiting guest execution.
Production osjeruntime01 removes diagnostic hooks/counters; no benchmark claim
or default promotion yet. All74 engine/dependency archives remain unchanged.
Unpooled public run.5TCzNj69 passes API/private probes but Google fails at
Manifest(Capacity),7977 live mappings/41424pages. ADR0112 adds whole-owned2MiB
backing pools with exact small-extent metadata, dirty-range zeroing and last-free
retirement. run.JWlSoYpX/osjepublic05 passes public APIs, worker/late-free checks,
large release and9000 simultaneous4KiB extents using17backing maps, returning to
the starting backing byte count. Google consent renders, but the diagnostic run
reaches its120-second deadline before interaction; retained separately from
full browser acceptance. Production osjeruntime02 passes actual Google consent/search/scroll interaction
(run.Cn5Bi208). Its unprofiled Speedometer run.1DYxIoOw completes all480steps
at28.78 with final render inspected; it does not beat the retained allocator or
Linux and is not promoted. Evidence: allocator/jemalloc-{google,speedometer}01.
The subsequent90-second diagnostic profile (run.EV9DdQ6z) resolves8809samples;
40.10% of weighted cycles are the explicit idle symbol,3.23% private jemalloc,
2.46% OS/Rust. This short whole-window sample is not scored-phase attribution.
Raw profile stays on Spark3; no new bulk trace copy into source history.

User direction: avoid repeated full-browser runs and sprawling evidence. Fix
clear subsystem design weaknesses with focused verification; reserve integrated
browser measurements for meaningful combined changes. The backing adapter now
uses an address hash index, a non-full-pool list and recycled descriptor list,
removing4096-slot release scans and searches through inactive descriptors.
Exact owned release and reused-range zeroing are unchanged. Pinned native ARM
compilation and a Spark2 host service model pass descriptor exhaustion/fallback,
recycling,9000live extents and30000mixed content/alignment operations. This is
not guest acceptance of the new index; combine its focused guest check with the
next native integration, without repeating unchanged browser acceptance now.
See allocator/backing-pool/ and ADR0112. Linux comparison VM/service restored.

General owner-ledger improvement (ADR0113): anonymous backing and mmap tables
now share a fixed-capacity AVL address index with stable owner slots and recycled
metadata. Exact lookup/range pinning/insertion/removal are logarithmic; vacant
slot admission/live count are constant-time. This affects every allocator and
does not depend on experimental jemalloc. Spark2 focused tests pass20000 model
mutations, stable pins through owner churn, exact release/alignment/zeroing,
mapping poison checks and the exported allocation boundary. No new full browser
run. Metadata adds32bytes/slot per ledger; integrated native construction/stack
and real-owner validation remain next, together with the prior backing-pool
index change. No speedup or Linux parity is yet established. Compact evidence:
tests/runtime-performance/owner-index/; full logs stay on Spark2.
Freestanding ARM/x86 checks and Spark3 image build run.ow3OxPI6 pass against
unchanged osrpmallocruntime01. Linked setup uses4519328bytes within its8MiB
stack; this is not whole-call-chain or guest proof. No new benchmark run.
Native follow-through: run.54J6Z4tT now passes the bounded owner-ledger case on
Spark3 ARM/KVM,8GiB/1vCPU. Real64-owner allocation/zero/reuse/pin checks and32
VM/protection/futex mismatch/unpin checks complete with normal guest shutdown,
no timeout and no Ladybird entry. Two focused verifier/option tests and source
policy pass; gpt-6.1-sol independent safety review found no blockers. Generated
jemalloc header copies moved to ignored retained evidence with exact hash/location
records. This is native correctness acceptance for the owner index, not evidence
of a benchmark gain. Next: combine useful OS changes on the retained fast allocator;
experimental jemalloc remains unpromoted and the Linux30.49 target remains unmet.

Native libc memory interface (ADR0114): freestanding compiler semantics leave
ordinary fixed-size memory calls opaque. An opt-in consumer header now exposes
supported memcpy/memmove/memset builtins, preserving ABI addresses/out-of-line
fallback and excluding libc implementation builds. Pinned C/C++ codegen and
Spark2 guarded host execution pass; unsuccessful wrapper approaches are retained
separately. Actual unchanged Interpreter.cpp is byte-identical. Unchanged Skia
SkOpts.cpp reduces memcpy call sites1463→4 and text143380→66496bytes; this is not
a performance result. All541 raster objects rebuilt with four jobs after verifying
12112 prepared source files; the other75 archives and bridge match the retained
rpmalloc parent. Candidate osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c
passed the integrated ARM/KVM run at31.47 and actual Google search/scroll.
No default promotion. Evidence: tests/runtime-performance/memory-interface/.

User scope update (2026-10-28): rebuilding unchanged Ladybird sources for new
OS/runtime support of detected ARM CPU features is now authorized. Engine and
benchmark source/behavior remain unchanged. Earlier unchanged-archive checks
still describe their specific trials; future CPU-feature trials may rebuild those
archives with recorded ISA requirements. Next: explicit LSE capability admission
before any LSE-dependent image executes, pinned feature-aware build provenance,
then an isolated browser measurement with the current allocator. Avoid an opaque
host-native CPU target and do not mix allocator replacement into that comparison.
ADR0111 now implements the bounded armv8-a/armv8-a+lse artifact contract and
early CPU admission. Spark2 policy tests pass; effective-flag checks cover the
recorded baseline C/C++ commands and reject conflicting ISA overrides. The LSE
foundation run.kX1zLcEx passes on Spark3 KVM, including an actual LDADDAL probe
before Rust entry. The same ELF on Cortex-A53 TCG is rejected at the intended
entry halt loop (PCffffffff800019f8, Atomic field0), observed through QMP. This
diagnostic cfg proves admission, not yet feature-artifact browser integration.
All19,393 prepared Ladybird source files match the previous normal-RAM closure.
Full LSE build completed on Spark2 with four jobs: parent lse01 descriptor
ab36381fa1e4088eb2adcc929856af1065c9aac80a838dc2b38459b920d7a7dd.
Audit reports zero failures, with its seven existing coverage limitations retained.
The first interface derivations failed on stale baseline compile-database records;
they are retained separately. Corrected recipes30 re-scans actual dependencies,
verifies the same50 unchanged allocator-header consumers, and builds oslsesmoke02
and oslseruntime02. All74 engine/dependency archives match their LSE parent.
run.lq4m3ohW/oslsesmoke02 passes the public allocator guest checks and genuine
Google consent rejection, search and scrolling with inspected guest output.
The isolated non-diagnostic Speedometer run.OTcOEKe5 completes29.39, all480steps,
with final guest output inspected and normal QMP completion (no timeout). No gain
over baseline29.60 or Linux30.49 is established. Raw results/configuration and
per-suite means are retained in evidence/speedometer02. This trial uses the
pre-clock baseline to isolate ISA effects; the newer clock capability remains a
retained general OS improvement, regardless of its benchmark impact.
Evidence: tests/arm-cpu-features/. No LSE performance/default-activation claim.

**Current user direction (2026-10-27): measured subsystem improvements.**
The active goal is to exceed the retained Linux30.49 result by improving only
the OS and interface layer. Do not change Ladybird implementation or workload.
Earlier engine-scope profiling remains historical diagnostic evidence. Ordinary
OS derivatives preserve Ladybird archives byte-for-byte; the explicitly authorized
CPU-feature rebuild preserves engine sources and records changed ISA/artifacts.
Best retained unprofiled experiment: **29.60 runs/minute**, run.LP78ZvBL
with opt-in osrpmallocruntime01 public rpmalloc, default scalar copy and no
diagnostic hooks; all480steps and final render retained. Current mimalloc build
run.KfdsOn8k scores28.49. The replacement improves15/16 suite mean times in this
first comparison. The unchanged candidate confirms29.60 after29.43, with all
480steps and final render verified in both runs. Native working-set run.7jN0wTk2 passes32cells/96samples;
all16 public-allocation medians are lower than the retained owned-blocks mimalloc
control. The allocator is retained as the next performance candidate; default artifact
promotion remains separate. Default remains mimalloc. The earlier exact16-byte copy trial
scores28.69 but stays disabled because broader host cells include regressions.
The Linux30.49 target is still unmet. Current general pointer-chase controls
mostly match Linux cache/memory latency; the actual benchmark gap is primarily
synchronous work, not asynchronous/frame waits. The current-build CPU profile completes at28.45 (diagnostic only), with
38,645 resolved samples. Allocator free-list locality is the next isolated
OS/libc experiment; the large clock fraction includes unscored polling.
See tests/runtime-performance/pc-profile/evidence/native03/.
The optional next-free-block prefetch trial run.UTURnwf9 passes32 allocation
cells but has mixed results and small-working-set regressions; rejected for
production. Raw results and unchanged controls are retained under
tests/runtime-performance/allocator/working-set/mimalloc-prefetch-native01/.
Next work should address measured general allocator locality or copy costs,
not poll/wait timing or engine changes.
Additional Spark1 host screening rejects a private small-object pointer cache:
it adds overhead in most working-set cells. Pinned mimalloc3.6.0 also regresses
medium/large cells at the current ARM codegen settings; a separate run disabling
detailed statistics does not remove those regressions. Each matrix completes
32 processes/96 samples with content/ownership checks. These are host controls,
not native acceptance or new browser scores. No allocator default changed.
Sources, exact commands, hashes and unsuccessful candidates are retained under
tests/runtime-performance/allocator/{mimalloc-v3,mimalloc-v3-controls,small-cache-host01}/.
Next investigation should isolate scored-work allocator costs before another
implementation choice; whole-run sampling includes substantial unscored waits.

An OS-only copy histogram now isolates exact short lengths (disabled by default).
Diagnostic run.mWxzy1sT failed at426/480 after TLS Closed loading Flight
ui/main_selector.js; original600-second timeout expired. Pre-failure traffic
contains4.87billion copies,94.37% of exact length16; this includes internal waits. The private early exact16 load/store candidate passes
Spark1 guarded/overlap tests and improves that host cell about12.5%, with some
other-cell regressions. run.9RjKKZG9 completes28.69 unprofiled,480steps with inspected final render.
Default remains scalar; small single-run gain does not establish broad benefit.
ADR0109 now adds one bounded fresh-connection recovery attempt before response
bytes, for unsent requests or GET/HEAD. Original ID/deadline/poll budget and TLS
identity checks remain intact. Spark2 client tests pass; run.JIJNFw0C recovers
from one real injected TLS closure, renders the page and accepts QMP Start.
Its180-second diagnostic ends without a benchmark score; no timeout increase
or engine change. The underlying scheduling/closure cause remains unproven. No engine archive
rebuild, default-artifact promotion or completion claim is authorized by these results.
OS compositor candidate: immutable images now retain validation-derived opacity;
opaque RGBA uses row copies and BGRA uses channel conversion without per-pixel
alpha dispatch. Surface publication reuses its exclusive validation result rather
than scanning twice. Spark2 focused tests15pass and independent composition
oracle pass. Host opaque composition and publication improve; mixed-alpha timing
is roughly unchanged/slightly slower. Native run.KfdsOn8k completes28.49 unprofiled,480steps/10iterations/16suites;
Start, active workload and final display inspected. Current scalar-copy build
accepts the compositor change, but the single score is close to baseline28.42
and does not establish an application gain or exceed Linux30.49. The30known
Inferno errors remain. Evidence: tests/runtime-performance/opaque-composition/.
Pinned allocator screening now compares mimalloc2.5.2, snmalloc0.7.6 and
rpmalloc2.0.1 on Spark1 with the same16 working-set cells. All144 samples pass;
rpmalloc improves allocator-only timing, with mixed payload-touch results.
Private native rpmalloc port compiles on Spark2 and passes actual ARM guest
ownership/lifecycle/zeroing/alignment/realloc/unmap checks in run.5hVg12Wp.
Google rendering and QMP scrolling work afterward. Public allocation remains
mimalloc; this is not a new browser score or public replacement acceptance.
The opt-in public replacement rebuilds all50 allocator-header consumers and the
OS bridge consistently; all74 engine/dependency archives remain unchanged.
First public candidate osrpmalloc01/run.b7u9Lr0O stalls during API checks and is
retained as failed, with no browser acceptance. Its expanded alignment support
left huge-allocation metadata using a16MiB mask; a focused Spark2 reproduction
fails at16MiB alignment. Correcting that mask to the256MiB span passes through
128MiB alignment, including zero-size allocations. Instrumented osrpmalloc02 was
built but not run after this cause was identified. Corrected osrpmalloc03/run.AaX6Gct3 passes native public allocation APIs,
alignments through512MiB, failed-realloc preservation, thread-exit/late-free,
and real Google HTTPS search/scrolling with inspected output. Default remains
mimalloc. Non-diagnostic osrpmallocruntime01/run.cWYvAbib completes29.43,480steps,
with the same30 known Inferno exceptions and inspected final render. This is
below Linux30.49; no repeatability or default-promotion claim. public-native03
and speedometer01 retain corrected guest and benchmark evidence. Native working-set run.7jN0wTk2 also passes32cells/96samples and the exact
checksum; Google renders afterward. Costs and raw samples are in working-set01.
The same allocator candidate confirms29.60 in run.LP78ZvBL, all480steps and
final render verified. Next: continue measured OS/interface work toward Linux30.49. No Ladybird changes or benchmark-specific branches. Evidence: tests/runtime-performance/allocator/
{alternatives02,rpmalloc/}; port: toolchains/cxx/libc-rpmalloc/.
ADR0110 separates immutable ARM counter reads from mutable Host State. First
native probe run.GC9tOs0L passes256pairs/15loops at about67ns/call and renders
Google HTTPS with QMP scrolling. Foreground eligibility publication removes the
remaining shared-State admission read while retaining busy/poison/IRQ/work rejection;
5 focused tests pass. Native run.wOGgPtMw passes the clock probe at about30ns/call
and actual Google search/scrolling. Both diagnostics retain their original120s
timeout status; these are specific probe/interaction observations. Source policy
rejected initial architecture dispatch in shared Host; corrected optional capability
selection now lives in architecture Runtime. Corrected policy and x86 threads
compile pass. Pre-correction run.TiFJm014 was stopped before Start with no score;
corrected run.Qthnenh9 completes29.25 without diagnostic hooks, all480steps and
final render inspected, with the same30knownerrors.15/16 suite means are slower
than the allocator-only29.60 run, mainly Sync time. Final corrected clock probe
run.s6xY2gU5 passes at30.11ns/call and stops after PASS before its deadline.
The clock change is retained as a verified general clock-service improvement,
independent of its unproven Speedometer benefit. The user explicitly permits
improvements without a score increase. Isolated CPU-feature comparisons use the
earlier clock baseline only to keep variables separate. Lower clock-call cost
is not claimed as a browser gain, and Linux30.49 remains unmet. Patch/source hashes are retained
in tests/runtime-performance/clock-reader/.
Keep genuine Ladybird, native UI and services in the shared OS address space;
make execution and resource ownership native rather than process-shaped.
Native applications are integrated into the OS image; no general native
application loader is planned.
The user now authorizes mapping benchmarks, Linux source research and general
performance improvements, including substantial subsystem changes. Preserve web
semantics; Speedometer 2.0 must remain the genuine official workload. ARM/KVM on Spark3 remains primary; preserve x86 work. Use 8GiB for
new Google/Speedometer runs as requested, matching the Linux reference RAM.

**Subsystem quality constraint:** improve general-purpose subsystem behavior;
Linux and Speedometer are measurements, not implementation targets. No VM-specific
or benchmark-specific shortcuts. Capability retention relies on immutable CPU
identity, not a hypervisor detection path; copy primitives implement standard C
semantics for all callers. Judge workloads across sizes, alignment, ownership
counts and correctness boundaries, not just the browser score.

**Active performance goal:** reach Linux-level or better genuine Speedometer2.0,
not stop at a single mapping improvement. ADR0099 now admits the concrete ARM
exclusive table owner once, validates touched paths and writes incrementally,
mutates mapping metadata in place, and preserves explicit full diagnostic audits.
The separate generic defensive path and x86 runtime remain intact. Focused
memory tests and independent source reviews pass. run.SAbBNcXi completes the
native matrix: at512 live owners,4KiB roundtrip26.048µs,1MiB187.152µs,
16MiB2.630ms; the latter two beat retained Linux medians. run.IwlrDZGa adds
retention of immutable CPU feature identity (avoiding repeated KVM ID traps)
and removes duplicate zeroing. Actual mutable controls remain freshly read.
The small-range all-level ARM TLBI path passes the mapping matrix and retired
alias fault probe; its isolated timing benefit is not established. The genuine
Speedometer run.Gg79JOHr completed at23.65 versus Linux30.49, with the same30
known Inferno errors. No overall parity is claimed. General scalar memcpy/memmove
replacement now passes guarded-boundary/overlap tests and both matrices in
run.xvwPZPQ7; run.JuewUQ9P completed genuine Speedometer at24.25 (Linux30.49), with the known
Inferno errors. Remaining gap is not explained by copy throughput alone.
Raw before/after measurements, failures and Linux source references remain in
tests/mapping-performance/. Continue measuring and implementing consequential
subsystem changes until the requested comparison is met or a concrete blocker
requires user input. The user authorized committing this performance checkpoint
on2026-10-27; further implementation remains separate.

**General memory subsystem follow-through:** ADR0100/0101 now provide pinned
standard memcpy/memmove/memset implementations, with explicit Normal-RAM/ABI
contracts, early CPU-instruction admission and per-call fill capability fallback.
Guarded/overlap/truncation checks and final linked-symbol inspection pass. The
full fill image completed24.05 in run.RdzV3kTk (known30Inferno errors); this is
not an application-score gain over24.25. Fresh real Google HTTPS/search and
physical scrolling passed manual guest review in run.xG90AvQY.

ADR0102 replaces linear frame metadata scans/compaction with stable slots,
address-neighbor coalescing and an augmented free AVL index. Exact first-fit,
reservation, capacity/error-atomicity and infallible lease release contracts stay
intact. Focused/model tests and source review pass. Host4096-live allocate/drop
pairs improve11.5–27.9µs→0.034–0.669µs, with small-single-live overhead18→34ns
and double metadata storage. Largest profile mapping guest run.HLOSvoYV and
ordinary display run.lBaPQRcH pass; linked stack prologues are retained. Genuine
Speedometer run.VEuzaij5 completed at24.30 with the same30known Inferno errors;
no application gain over the preceding24.05–24.25 is established. Real Google
HTTPS/search and physical scrolling passed manual guest review in run.hMadtWk0.
Original unverified automated statuses remain separate from manual evidence.
See tests/mapping-performance/native/evidence/{speedometer,google}-indexed/.
Linux parity is not established.

**OS-only follow-through:** actual final guest ELF confirms byte-at-a-time
memcmp. Pinned Arm comparison candidate passes the focused native guarded
`memory-compare` case in run.AdBImEvl, including exact matrix validation and
all first-difference positions across scalar/SIMD thresholds. First build
run.1C0cQitm failed a local assembly-label collision; mechanical namespacing
corrected it in the fresh run. Source policy run.NchNUkJy and focused parser
tests pass. Separate mlibc mutex fast-path candidate removes unconditional
waiter marking while preserving contended wake-all. Actual-source host checks
cover contention, unlock/park races, recursion, errors, timeout and payload
visibility. Native backend smoke run.y0qZaU0D now passes forced contention,
condition publication, timed lock and recursive/errorcheck operations. Real Google
HTTPS/search/scroll also passes manual rendered-guest review. Bounded independent
review found no blockers (audits/2026-10-27-os-runtime-review.md).

The OS-only boundary sampler profiles libc allocation/futex calls, not Ladybird.
Its first compile exposed conflicting freestanding cstdint headers; using the
C stdint interface corrects that. Diagnostic run.HhPuOYTu then stalled before
kernel startup when TLS-dependent hooks were also inserted into global memory
primitives. It was stopped and retained as failed; corrected profiling excludes
these early-boot primitives. Fresh osprofile03 run.dlUN3Vmw completes all480steps at22.98 with visible
result inspected; this diagnostic score includes profiling overhead. Final
counters record641million malloc and640.7million free calls; inclusive sampled
durations include clock overhead and must not be summed as exclusive CPU time.
Host actual-header allocation matrix finds warm frg competitive with glibc,
so native wrapper/TLS/lazy-check costs are being isolated before changing slab
algorithms. The actual malloc/free reserve640/656byte frames even with debug
logging disabled. Native allocation diagnostic run.rPavN8DX passes468samples
and4cross-thread checks. Typical32..4096byte pair costs are25ns through libc,
18ns through allocator getter,14.8ns through TLS getter,10.8ns through the same
cached pool. Source-specific cold debug helpers and outlined lazy initialization
now build as candidates; generated common malloc/free frames shrink to32bytes.
Host dynamic-debug/order and lazy publication tests pass; bounded independent
review finds no blocker. Native optimized matrix/debug/API acceptance is next.
A separate BSS-only primitive counter diagnostic is prepared without pre-TLS
state dependencies; this establishes actual call frequency before further
string-routine work.
Uninstrumented osruntime01 contains only libc mutex and memcmp changes; all
engine archives remain unchanged. Full application gain and Linux parity are
not established. Evidence: tests/runtime-performance/{os-profile,os-runtime,allocator}/.

**2026-10-28 measured OS continuation:** mutex/memcmp run.NLvuQ73G completes
24.59; cold allocation wrappers/private lazy getters pass native debug/API and
468-sample matrix in run.JovwpFe1, then uninstrumented run.nIkhq1mu completes
24.74. Engine archives remain identical. These small cross-run differences are
not established causal gains. Spark3 has two CPU classes; historical native and
Linux runs were unpinned. New reversible affinity records constrain both VM
processes toCPU5 (idle comparison VM moves toCPU6). Controlled Linux completes
29.67; historical30.49 remains the target, not silently replaced.

CPU5 diagnostic run.dl3vE967 completes24.74 and produces33,460 flat guest-PC
samples with0% unresolved. Whole-window weighted cycles include u128 division
19.58%, delay17.67%, frg slab allocation5.30%, OS composition1.94%, kernel heap
reserve1.80%. This includes waits outside scored phases, no callchains, and
cannot be interpreted as predicted benchmark gains. Actual compiler-builtins
strlen bypasses the libc counter; its zero counter is explicitly uncovered.
Mixed host allocator matrices show slab-only mixes competitive with glibc;
65536-byte large allocation mapping is the weaker path. No slab rewrite follows.

ADR0104 integrates exact cached ARM counter-to-nanosecond conversion, preserving
existing ceil deadlines. ADR0105 adds bitmap free-run indexing to the owned
kernel heap with exact first-fit and authoritative bitmap admission. All10heap
API tests, platform tests and source policy pass in Spark2 integration01; bounded
review finds no blocker. x86 display build run.barBQ3D3 passes. ARM Google attempt
run.RwqHzdCH fails fixture readiness because the Linux HTTPS server still owns
8443; it is a distinct harness failure, not guest execution. Server stopped and
fresh run.V3BSgWtL passes real Google HTTPS/search/scroll with inspected guest
output. CPU5 run.C2h7TGVY completes all480steps at24.87 with final render inspected
and the same30 known Inferno exceptions. Prior run.gmdZVD5Z was manually stopped
because operator-delayed Start left insufficient benchmark time; no result is
claimed for it. This small score change is not a demonstrated causal gain.
Evidence: tests/runtime-performance/heap-time/. Linux parity is not established.

The next candidate caches exact dead libc allocator backing leases (256slots,
64MiB including pending eviction), preserving raw owned mapping admission and
explicit reclaim. Application mappings are not intercepted; Ladybird archives
are unchanged. Source-derived host tests pass1219maps/1219exactunmaps, including
concurrent eviction/reclaim accounting and allocation-failure retry. Native
baseline run.K0IhNuAk and CPU5 candidate run.VKaVgn8o pass18samples and all
native reuse/alignment/zero/realloc/cross-free/budget/reclaim checks. Candidate
Google HTTPS/search/scroll passes rendered guest inspection. Large warmed pairs
are typically~150ns with several retained2.7–5.3ms batches; baseline was unpinned,
so no exact same-core speedup claim. Production osruntime03 keeps all engine
archives identical. Full CPU5 run.r9O1In3a completes26.44, all480steps, same30known Inferno
exceptions; actual final rendering inspected. This combined-cache/compositor
single result is encouraging, still below Linux30.49. Fresh host-PC profiling
run.0V3CqwGS completes26.27; all35,365samples resolve. Clock polling dominates
unscored wait-inclusive cycles; compositor falls to0.61% flat share. The profile
is diagnostic, not a prediction that eliminating waiting improves the score.

OS scene composition now uses clipped row spans, hoisted solid premultiplication
and exact transparent/opaque paths.640 differential scenes plus256alpha cases
and existing scene tests pass on Spark2, both no_std targets build, source policy
passes. Four release fixtures improve21.5–86.3%; no isolated compositor benchmark gain is claimed. Frozen run.r9O1In3a includes
this change and the large cache; combined score26.44. Actual Linux after-result
smaps uses4KiB pages with no THP in either WebContent process; missing hugepages
cannot presently explain the Linux advantage. Further mapping work needs measured
TLB evidence, not an assumed benefit.

**Next platform work (ADR0103):** reconstruct the entire pinned C/C++ closure
with accepted native overlays, then compare strict and ordinary-Normal-RAM
compilation in separate builds. Default toolchain policy remains strict; the
candidate opt-in preserves ARMv8-A, EL1 TLS, libc++ and device-code separation.
Source preparation now succeeds from authenticated archives. Clean preparation
exposed reverse-patch auto-detection and an incompatible later shared-adapter
layer; corrected recipes explicitly select accepted ARM adapter14. The initial
build launch also exposed missing build-script pins, now included. Failed runs
remain distinct. Spark2 isolated strict06 and normal01 builds completed (four jobs each,
eight aggregate while concurrent);
accepted inputs14 and activation locks are unchanged. Strict05 exposed a missing accepted logging-header installation; strict06
corrects it. Collection exposed a missing explicit LibDNS target; both builds
retain failed collection attempts and successful corrective commands. Both
produce76archives/7026ELFmembers;4698C/C++ compilation records per build pass
policy checks. GN/Make per-TU and complete member-source mapping gaps remain
explicit in the audits. Strict Google trial run.eWsGRf1A stopped before QEMU
on port8443 conflict; corrected run.zAXl9nqM renders real Google and search.
Normal-policy run.LsqkWJCE also passes manual real Google HTTPS, consent,
keyboard search and physical scrolling. Both original automated unverified
statuses are retained separately. Strict run.7GETYYtp completes Speedometer2.0
at24.13; normal run.vdlhtbTD completes at24.37, both10iterations/16suites/480steps,
with the same30known Inferno errors and absent confidence statistics. The~1%
single-pair difference does not explain the Linux gap or establish a robust gain.
Optional diagnostic profiling now has a separately built derivative
with JS/GC/style/layout/display-list/raster scopes and five-second aggregate
samples; its first missing-prototype build failure remains separate from the
corrected build. Diagnostic run.4UqFY3m9 completes all480 steps at24.29 with the
same30errors, versus24.37 without these scopes (~0.3% lower in this single pair;
not a precise overhead estimate).80 complete samples report no clock errors or
profiling stack overflows. The last sample records exclusive elapsed totals:
JS/native callees151.98s, GC28.37s, raster23.86s, style7.98s, layout1.67s and
display-list recording0.50s. These are cumulative wall times including startup
and loading, omit active scopes/uninstrumented work, and are not a complete
benchmark CPU-time decomposition. Native presentation separately records~7.88s
composition/~1.52s scanout; mapping~3.88s. Do not add overlapping telemetry.

Next consequential investigation: split the dominant JS/native-call path into
interpreter, C/C++ runtime primitives and small-object allocation costs, and
collect matching Linux scopes with effective CPU/library differences controlled.
GC is the next largest measured category, ahead of rasterization; style/layout
and mapping are not supported as the main remaining target by these samples.
No Linux parity claim, no benchmark-specific shortcut, and no default activation
change from this~1% compiler-policy pair. Evidence and analysis:
toolchains/cxx/arm-browser/derivative15/evidence/ and
toolchains/cxx/runtime-profile/evidence/. Linux reference HTTPS fixture restored
after native trials; existing reference VM/browser left running.

**Current architecture implementation:** reusable native executor in
services/executor; explicit native CPU surface write/publication/retirement in
ui/scene; genuine ARM derivative14 paints directly into OS-owned BGRA storage.
Native desktop retains that same allocation. The browser personality remains a
C ABI adapter. Existing native owned page/mapping interfaces already provide the
bulk-memory boundary, so no duplicate memory manager or POSIX service was added.

Focused executor/surface checks and ARM image builds pass. Independent ownership
review and source-policy checks pass. The fresh8GiB guest completed Speedometer2.0
in run.1AYb0YED: **6.458runs/minute**,10iterations/16suites/480steps, with actual
start/running/result screens and physical input. All30known Inferno errors and
missing confidence statistics recur. This is lower than the historical7.046;
no speedup or isolated architectural performance attribution is claimed.
Evidence: tests/native-architecture/evidence/speedometer/.
Fresh derivative14 Google navigation/search and post-load scrolling also pass
manual guest review in run.ij8Ruc1K, with physical QMP input, actual image/text
results and real browser URL/title observations. Evidence:
tests/native-architecture/evidence/google/. Raw automated diagnostic statuses
remain unverified; manual evidence is recorded separately.

The prior8GiB boot capacity and native heap allocation failures are retained
separately in tests/native-architecture/evidence/failures/. Table arena8192
preserves the verifier's covered-memory bound; native UI heap growth128MiB
supports overlapping old/new surface generations. No algorithm tuning.
The preserved x86 NativeView source/artifacts are unchanged. A full x86 build
remains blocked by the pre-existing dirty entry.cpp vs pinned artifact mismatch;
both-target executor/scene compilation does not claim x86 guest acceptance.

Fast iteration: `scripts/remote.sh run --target aarch64 --case pass` builds and
runs one selected guest with normal provenance and outcome checks, explicitly
recording that host suites were skipped. `test` retains its complete checks.

Status is evidence-based: **verified** means the stated scope passed its checks;
**implemented** may still need guest integration. Neither means the whole goal
is complete. Update this file when a feature lands, a guest result changes, or a
new prerequisite is discovered. Keep checks focused on changed behavior and real
blockers; do not repeat passing checks without a reason.

## Current ARM browser checkpoint (2026-10-27)

- **Genuine Google form search verified** in run.lcbIEqAX: real public HTTPS,
  physical search-box entry, matching image/text results, stable background
  loading and responsive post-load scrolling. Evidence:
  tests/arm-google/evidence/final-form-search/. Public Google uses MAP8192 and
  audited stack headroom; the prior MAP4096 failure remains separate.
- **Speedometer 2.0 completed** in run.vyFjD4ys: official **7.046 runs/minute**,
  default 10 iterations, 16 suites, and 480 completed steps. Original JSON,
  actual result screen, physical input, configuration and pins are retained in
  tests/arm-speedometer/evidence/2.0-completed/. Instrumented ARM/KVM profile,
  1vCPU/2GiB, genuine inputs13, MAP4096/TABLE2048/EXTENT8704/TLS quarantine256.
  No benchmark, workload, clock, networking, or browser substitution.
- These are manual guest outcomes. Raw automated diagnostic statuses remain
  unchanged. The observed QMP reset after acknowledged quit has a focused fix
  with retained-transcript replay; it does not grant visual acceptance.
- Actual slab reuse and the 65th quarantined TLS record are verified. No GC
  threshold/cache policy change or early TLS reuse was introduced.
- **ARM Linux comparison completed:** genuine Linux Qt Ladybird at the same
  engine revision/Clang19.1.1/O3/CPU painting completed Speedometer2.0 with
  **30.49 runs/minute**,10iterations/480steps. User-directed1CPU/**8GiB**,
  same960×668/DPR1. AluminOS's retained1CPU/2GiB score is7.046: Linux score
  is4.327× higher. Full results/screens/configuration:
  toolchains/linux-comparison/evidence/completed-03-8g/ and evidence/comparison/.
  Qt/process/libc/stdlib/display, RAM, serving admission and native diagnostic
  overhead differ; this is a platform-stack diagnostic comparison, not an
  isolated kernel measurement. The Linux VM remains running on Spark3.
- **Benchmark caveats now explicit:** both completed runs log30 shared Inferno
  `_unmounted` errors; completion is genuine but not a clean compatibility
  pass. The optional shared statistics.js asset was not served, so no official
  confidence interval is claimed. Original scores/JSON are unchanged.
- Linux's failed concurrent-TLS admission and2GiB OOM runs are retained separately.
  Bounded queued admission preserves four workers/10s timeouts and authentic
  assets. User requested8GiB and performance focus; memory investigation stopped.
- **Deferred performance investigation (after this architecture tranche):** vanilla suites take15.6–18.5× longer on
  AluminOS, Flight8.18× andjQuery6.32× in these runs. Profile the actual DOM/
  allocation/mapping/layout paths behind those gaps before assigning causes;
  no new timeout increases or speculative allocator redesign. Resolve shared
  Inferno compatibility/reporting-asset limitations before claiming a clean
  benchmark comparison.


## Foundation and execution

| Feature | Status | Next necessary work |
| --- | --- | --- |
| Reproducible Limine boot, pinned firmware, immutable build/guest evidence | Verified on both targets | Retain through later changes |
| ACPI-only early discovery through uACPI; serial and board termination | Verified on both targets | Full native Host, namespace/root resources and real ECAM reads verified on both targets |
| Shared typed memory model and page-table builder; both hardware encoders | Verified host tests and both-target builds | Use for the allocator and device mappings |
| Owned 4 KiB active page tables, retained boot/ACPI storage | Accepted on both targets; resolved memory exceptions retired | Runtime mapping and reclamation remain separate work |
| Capacity/corrupt-table rejection before activation | Verified in guests on both targets | Include in final memory result |
| Hardware write/NX/retired-alias protection probes | Verified on both targets; all sixteen images pass | Retain targeted regression coverage |
| Heap allocation/deallocation | Verified bootstrap and owned growth; measured word-aware allocator fix and x86 text/browser guests | Per-component accounting and reclamation; finite capacities remain |
| Physical-page allocation and ownership/reclamation | Accepted real writes/reuse on both targets; later x86 owned growth/mappings and device-bound DMA are exercised | General concurrent/restart ownership and broader platforms |
| Growable application heap and low virtual-address GC allocations | Verified 32 MiB owned extension in x86 text guest. New x86 Cxx guest verifies low-VA owned map/protect/unmap/reuse and executes on a guarded 1 MiB stack | Real browser libc/GC now uses the owned allocator; verified retired-VA reuse now prevents cumulative empty-table exhaustion; finite peak capacity, permission-fault and general mapping acceptance remain pending |
| Component crash unwind/restart | Accepted owned filesystem panic cleanup, two fresh restarts and destructor-panic termination on both targets | Extend the scoped boundary to actual application components |
| Scheduling and component heap accounting | Accepted bounded x86 two-thread guest: yield/park/wake/join, TLS/FP preservation and reclamation | Guarded backing, personality TLS and thread-aware component panic ownership |
| Interrupt interface with GICv3 ITS/LPIs and LAPIC/MSI-X | Both backends source-reviewed; timer IRQ guests pass both targets; SCI/MSI-X/LPI delivery pending | Both backends before driver consumers |
| Timer interface with generic timer and TSC deadline | Accepted real arm/cancel/rearm with surviving display on both targets | Both hardware backends before scheduling consumers |
| SMP bring-up interface and both implementations | Not implemented | ACPI discovery, owned per-CPU state and ARM-correct publication |
| Runtime memory attributes and mapping operations | Accepted additive low-VA mappings, rejection/recovery and display coexistence on both targets | Both post-IRQ RAM mapping probes and ACPI/ECAM integration pass; DMA admission pending |

## Storage and services

| Feature | Status | Next necessary work |
| --- | --- | --- |
| Native filesystem interface and RAM filesystem | Verified host tests and booted CRUD smoke on both targets | Expose to native services and load application resources |
| Persistent filesystem | Not implemented | Device-class block interface and initial block driver |
| Future ext4 backend | Planned | Implement the same filesystem interface over block storage; applications must not depend on RAM internals |
| PCI discovery and device-class block/net/input/display traits | Native PCI inventory accepted; x86 exclusive function/BAR and DMA used by real keyboard/tablet/network | Block/audio classes and second implementations with conformance suites |
| Virtio keyboard and absolute-pointer drivers | Verified x86 native keyboard/tablet events through four real DMA queues; runtime accepted | Preserve polling ownership; add event-driven delivery when needed |
| Networking, DNS, TCP and TLS | Native x86 TCP/TLS and persistent HTTP service deliver real HTTPS to Ladybird | General DNS/origin coverage, long-lived operation and throughput comparison |
| Time, entropy, configuration and resource loading | Reviewed x86 entropy and bounded boot wall-clock fixture; owned HTTPS boot inputs and authenticated resource installation verified in the finite x86 browser guest | General browser resource loading and long-lived wall clock |

The initial filesystem is volatile, uses owned Rust data and has no POSIX file
descriptors. Both kernels now exercise it through the real heap during boot;
the personality backend now exposes owned application file capabilities and
read-only browser resources. Its backend-neutral interface leaves ext4 available
without changing filesystem callers; persistent block-backed semantics remain unimplemented.

## Desktop and browser

| Feature | Status | Next necessary work |
| --- | --- | --- |
| Display output and CPU renderer behind a renderer trait | Accepted real framebuffer panels and matching QMP screenshots on both targets | Interactive desktop; GPU implementation stays outside this phase |
| System-owned retained scene graph | ARM native leased BGRA raster stores, retained desktop images and full Speedometer2.0 guest completion verified; previous x86 snapshot path preserved | Broader renderer/device implementations and app lifecycle |
| Windows, focus, shortcuts and pointer/keyboard input | Verified x86 dragging, opt-in corner resize and native browser physical input; observed DOM focus gates keyboard sequences | Broader shell and cross-application interaction |
| Text shaping, fonts and system IME | Verified x86 system dead-acute composition in genuine Ladybird: transient preedit then café | Broader shaping, grapheme handling and additional IME engines |
| System clipboard and copy/paste | Verified physical Ctrl+C/Ctrl+V transfers café between genuine Ladybird textareas through the system clipboard | Cross-application clipboard acceptance |
| C/C++ toolchain and libc personality | Actual x86 guest executes genuine AK String/LibURL through 24 native personality exports: IFUNC resolution, 8 constructors, 572-byte TLS and successful task return after host HTTPS. QMP desktop capture and independent finite runtime review pass; original aggregate host-cache failure and separate corrected host pass retained | Genuine browser integration is verified below; general ABI/library compatibility and lifecycle remain open |
| Browser resource image and dependency sysroots | Verified x86 76-archive linked browser, authenticated 77-file resources, actual activation and rendering | Broader resource and browser compatibility |
| Native Ladybird platform/frontend | Genuine ARM Google/search and Speedometer2.0; derivative14 native surface path verified by fresh benchmark. Historical x86 evidence retained | General lifecycle/restart; fix known compatibility issues separately from architecture |
| Browser HTTP response delivery | Actual native owner delivers authenticated /browser response to Ladybird; rendered nonce matches host request evidence | Broader request, cancellation and origin coverage |
| Real HTTPS page in a desktop browser window | Verified fresh x86 production run run.V8S2ay3t with real HTTPS, five scanout barriers and clean acknowledged quit | Port the browser runtime to ARM/KVM; no arbitrary-site compatibility claim |
| End-to-end typing through IME and copy/paste through system clipboard | Verified 38 acknowledged physical inputs, actual acute preedit and café in both browser textareas; complete command exits 0 | Retain focused acceptance; retired-VA reuse is verified; finite working-set limits and broader goal gates remain open |

## Completion gates

- One command on each target builds, boots and verifies the complete requested
  desktop/browser interaction. Current `scripts/remote.sh test --target all`
  verifies bootstrap/memory cases, not the desktop goal.
- The original goal names both targets; current development prioritizes ARM/KVM
  for faster iteration. Preserve x86 evidence and use focused checks on affected paths.
- Relevant architecture reviews, real guest outcomes and focused regression tests
  accompany changes. Current bootstrap shortcut expiries are not waived by this
  roadmap; memory acceptance and remaining runtime/unsafe/unwind obligations are open.
- Performance CI compares native paths with Linux guests under identical QEMU
  settings. **Not implemented; no performance claim yet.**
- Final audit must substantiate the whole goal and hardware-specification design,
  not merely accept isolated modules. Hypervisor and real-GPU work are out of scope.

Latest verified runtime evidence:
[sixteen-image memory and filesystem matrix](audits/2026-10-26-filesystem-memory-matrix.md).
New component behavior: [unwind and restart matrix](audits/2026-10-26-component-runtime-matrix.md).
Display behavior: [twenty-image matrix and actual screenshots](audits/2026-10-26-display-matrix.md).
Scoped acceptance: [memory and filesystem audit](audits/2026-10-26-memory-filesystem-acceptance.md).
All four bootstrap exceptions are retired with independent acceptance, including
[component unwind/restart](audits/2026-10-26-component-unwind-acceptance.md).
The declared stage remains M1; general component loading, scheduling and resource
accounting remain open. No expiry was extended.

Latest bounded mapping evidence: [runtime record](audits/2026-10-26-additive-runtime.md).
Both original aggregate runs exposed a host-wrapper import failure; corrected host
checks passed separately without repeating the passing guests.
Scoped [additive mapping acceptance](audits/2026-10-26-additive-acceptance.md)
excludes IRQ integration, unmapping and reclamation.

Accepted finite tranche: [persistent native runtime](adr/0022-persistent-platform-runtime.md) and
[full uACPI Host](adr/0021-acpi-native-host.md) have source review and both-target guest proof;
[independent runtime acceptance](audits/2026-10-26-native-acpi-acceptance.md) is complete for that scope. The [reserved work queue](adr/0024-reserved-deferred-work.md)
now backs the installed native Host; broader asynchronous service work remains.
Historical browser compile-only evidence: [22 engine archives and remaining LibWeb seam](toolchains/cxx/BROWSER.md);
that historical record alone implies no execution; later genuine x86 guest evidence is recorded above.

Current runtime evidence: [native ACPI runtime record](audits/2026-10-26-acpi-runtime.md).
The measured fixed-ledger exhaustion was corrected; all twenty expected outcomes
now pass. Original failures and diagnostic derivatives remain recorded.

Latest x86 input evidence ([independent acceptance](audits/2026-10-26-input-runtime-acceptance.md)): `input-wiring.Mbyem7M2`, invocation
`run-1793040334262310746-1688411`. The actual input guest passed eight ordered
QMP commands, baseline/final full-raster checks and acknowledged host quit.
The first aggregate command remained failed because a host fixture still expected
ten cases instead of eleven. The one-line fixture correction and separate
`input-host-correction.log` pass preserve that distinction; no guest rerun was
needed. Actual captures show the top window dragged from (448,240) to (568,320),
with the pointer at (620,335). Keyboard evidence is raw `a`/`b` delivery, not yet
IME composition, clipboard use or a running browser.

Latest x86 thread evidence: `threads.1iGKvB`, invocation
`run-1793041885717747012-1993242`, accepted in
[audits/2026-10-26-native-thread-runtime.md](audits/2026-10-26-native-thread-runtime.md).
Two real tasks preserved TLS/FP state, yielded/parked/woke/joined, returned four
backing leases and left the desktop visible. Stacks are bounded but unguarded;
this is not personality-thread or thread-aware panic acceptance.

The first x86 text run (`text-runtime.JoUQfI`) failed its 120-second deadline
during font construction, after real input admission and 40 MiB heap publication.
No text screenshot or IME/clipboard runtime acceptance is claimed. Original
logs are retained; the scalar allocator scan was corrected with measured word-aware scanning.

The corrected full x86 text command passed in `text-wordscan.ietpyV`, invocation
`run-1793043951566679756-2390680`: 28 acknowledged input commands, three actual
PPM captures, exact document result and clean acknowledged QMP quit. Parent
visually inspected empty editors, acute preedit, and selected/copied/pasted café.
The original timeout remains separate. [Independent runtime review](audits/2026-10-26-native-text-runtime.md) accepted this scope;
no Ladybird, HTTPS or new ARM runtime result is implied.

Browser input integration now retains the real native keyboard/pointer pair and
binds the six system Interaction exports. The combined x86 image links with the
working rendering fix; four focused routing checks pass. Native transient preedit
is wired separately from DOM contents. Source review and actual café/copy/paste
acceptance was initially pending. The diagnostic failure remains recorded; the fresh production command below now passes the complete finite x86 interaction.

## Latest complete x86 browser command (2026-10-27)

`./scripts/remote.sh test --target x86_64 --case browser --timeout 290`
completed with exit **0** on Spark2, fresh checkout `run.V8S2ay3t`, invocation
`run-1793068749454244473-2943182`. Actual kernel build/layout, focused host/policy
checks, real HTTPS request, bootstrap records, clock window, five captures,
38 physical input acknowledgments and clean QMP/process teardown all passed.
All five captures were visually inspected. [Evidence and exact identities](tests/browser-harness/evidence/acceptance-0082/README.md).

Earlier failures remain failures: clock allowlist, empty destination followed by
mapping capacity exhaustion, bootstrap-parser verdict mismatch, cancelled run and
occupied fixture port. The final pass does not prove sustained browsing: finite
owned mapping capacity, general browser recovery, cross-application clipboard,
performance comparisons and the suspended ARM objective remain open. No whole-M1
or whole-goal acceptance is declared.


### Retired mapping capacity correction (2026-10-27)

The diagnostic reproduced exactly **512/512 retained table pages**, with only
181,775 live leaves. X86 now recycles an affine owner's virtual reservation only
after successful whole unmap, CR3 invalidation, actual-root inspection and a
complete vacancy check. Live guards and failed-owner quarantine remain intact;
no memory limit was raised. Four focused Spark tests and all 24 four-owner
retirement orders pass. The new complete browser run `run.G8u7N7Hl` exits 0 and
includes 16 real guarded address-reuse cycles before Ladybird, followed by the
full HTTPS/IME/clipboard interaction. [ADR0083 and evidence](adr/0083-owned-virtual-reservation-reuse.md).
Finite peak working-set/fragmentation limits and independent review of the new
retirement rule remain distinct from this verified correction.

## Remaining original-goal gates (2026-10-27 inventory)

[Source/evidence inventory](audits/2026-10-27-goal-gap-inventory.md) records the
remaining work without repeating accepted guests. It is a parent inventory, not
an independent milestone audit.

| Feature/gate | Status | Next bounded work |
| --- | --- | --- |
| Native contract and image/personality dependency direction | ADR0084 extracts the unchanged contract inward; 31 focused tests, actual browser link/layout and 355-symbol comparison pass on Spark2 | Separate/enforce image composition boundary; independent review pending |
| Terminal, launcher, window resizing | System and genuine browser viewport resizing/restoration verified on x86; terminal/launcher absent | Native terminal and launcher |
| Pinyin and cross-application clipboard | Physical native-editor Chinese commit/copy/paste verified (ADR0090); actual browser pinyin preedit/cancellation plus Latin/clipboard/resize verified (ADR0091) | Native URL bar implemented (ADR0092), guest verification pending; terminal/browser transfer, Chinese DOM font coverage and complete candidate UI remain |
| Browser kill/reload and application restart | Not implemented; Exit quarantines and halts | Establish full component quiescence and reclaimable activation before restart |
| Per-driver SPEC and second-driver conformance | Partial normative ADRs; serial SPEC only under drivers | Record implemented specification subset, then missing implementations |
| SMP and whole M1 acceptance | Open | Preserve x86-only direction; no milestone advancement from finite browser pass |
| `cargo xtask demo` alias | Verified x86: `scripts/remote.sh demo` exits 0 with the same complete browser pipeline (ADR0087) | ARM browser port prioritized; broader shell/lifecycle and independent audit remain open |
| Linux-relative performance and upstream browser/library suites | Not implemented | Measured finite workloads with matching host/guest configuration |

### Native contract ownership (2026-10-27)

[ADR0084](adr/0084-native-service-contract.md) moves the typed backend contract to
dependency-free `services/native`. The libc compatibility path re-exports the
same types/traits; native backends no longer import their contract from libc.
The actual x86 browser links with unchanged exported symbol names. No guest was
rerun for this declaration-only move. The kernel image still composes
personalities, so this is progress toward I10, not completion of that invariant.

### System window resizing (2026-10-27)

[ADR0085](adr/0085-native-window-resize.md) adds opt-in corner capture, retained
geometry/clip updates and bounds observation. The complete x86 input command in
`run.CQD9XpWQ` exits 0 after 13 real input acknowledgments, a shrink to 300×220,
full-raster checks and clean quit. Both captures were inspected. Existing browser
windows remain fixed-size until frontend viewport negotiation is connected.

### Genuine browser resize and restoration (2026-10-27)

[ADR0086](adr/0086-browser-viewport-resize.md) connects system geometry to the
existing Ladybird viewport API through the owner queue. Dynamic hit-testing and
preedit clipping follow current bounds; shell capture is not forwarded as DOM
button input. Fresh x86 command `run.miRcGrHi` exits 0 after 46 physical input ACKs
and six capture barriers. Actual JavaScript viewport dimensions and CSS reflow
prove shrink to 840×568 and restoration to 960×668, with café preserved in both
editors. HTTPS, clocks and teardown remain enforced. [Evidence](tests/browser-resize/README.md).
Independent review and the broader shell/lifecycle gates remain pending.

### Named demo command (2026-10-27)

`./scripts/remote.sh demo` now runs the provisioned Spark2 `cargo xtask demo`
pipeline, defaulting to x86 Browser with a 290-second deadline. Run
`run.FZrc1CMt` exits 0: host/policy, genuine kernel build/layout, HTTPS,
46 input ACKs, six capture barriers and clean teardown all pass. The clock
check remains within its unchanged 300-second bound. Bare runner `demo` resolves
identically; weaker cases and ARM/all overrides reject before execution.
[Exact evidence](tests/demo-command/README.md). This closes the missing command
entry point, not the broader original acceptance contract.

### System pinyin engine (2026-10-27)

[ADR0088](adr/0088-system-pinyin-test-engine.md) adds a bounded system-selected
PinyinTest engine to the same typed Interaction service. Spark3 verifies
`nihao → 你好`, captured-selection replacement, focus cancellation, literal
fallback and native-editor clipboard transfer: 18 affected service/editor tests,
three existing browser bridge tests, x86 freestanding library build and policy
check pass. No guest run or visible pinyin claim. The actual embedded DejaVu font
lacks the required Chinese glyphs; CJK fallback and shell selection are next
integration prerequisites. [Evidence](tests/pinyin/README.md).

### System CJK font fallback (2026-10-27)

[ADR0089](adr/0089-system-cjk-bitmap-fallback.md) adds 29,349 genuine pinned
Unifont-derived CJK glyphs behind the existing system raster API. Five raster
tests, exact source-bit checks, scaled clipping, unchanged Latin output, x86
library compilation and policy pass on Spark3. Parsed-font heap remains
19,011,464 bytes; the fallback adds 970,992 read-only bytes. The actual mixed
Chinese/Latin production preview was visually inspected. No guest/pinyin-terminal
acceptance yet. [Evidence](tests/cjk-font/README.md).

### Physical pinyin in native editors (2026-10-27)

[ADR0090](adr/0090-native-pinyin-input.md): Ctrl+Space selects the system test
engine, with visible mode labels and repeat suppression. The actual x86 text
run `run.n891p2td` passes: physical nihao preedit, Space commitment, and café 你好
copy/paste between two editors; 46 ACKs, four inspected real captures and clean
QMP teardown. Focused state/service/font/harness and policy checks pass.
[Evidence](tests/pinyin-guest/README.md). This supersedes the earlier lack of
native visible pinyin evidence. Terminal↔browser transfer, browser mode selection,
a complete candidate UI/dictionary and the broader shell remain open.


### Browser system pinyin and bounded input delivery (2026-10-27)

[ADR0091](adr/0091-browser-system-pinyin.md): the unchanged real Interaction ABI
now handles Ctrl+Space with repeat suppression. The named x86 demo passes in
`run.WV2xCSFs`: full nihao preedit, cancellation/back-to-Latin, existing acute,
clipboard and resize/restoration; 66 ACKs and seven inspected captures. The
263.419-second complete-evidence window passes the original 300-second clock
bound. Two earlier timeouts remain failures. A partial-preedit checker gap was
closed with post-presentation snapshot evidence; key-only shell uploads were
removed and owner delivery now drains at most eight ordered commands, preserving
BUSY/error ownership. [Evidence](tests/browser-pinyin/README.md). No independent
review or whole-goal acceptance; URL bar/terminal and Chinese DOM rendering remain.

## ARM/KVM development priority (2026-10-27)

User redirected work toward performance and missing features, using ARM/KVM for
fast iteration. The current unmodified ARM foundation boots on Spark3 with the
new focused `run` action. Retained checkout `run.2TjtkIRK`, invocation
`run-1793080247030495845-751304`, guest
`aarch64-pass-1793080259274582332-751304`: wrapper exit 0, TEST PASS and QMP
`guest-shutdown`. Resume-to-shutdown: **6.328911 seconds**. Host suites are
explicitly recorded as skipped; this is a current foundation boot, not an ARM
browser or performance comparison against the larger x86 browser workload.

Browser port blockers, in execution order:

1. ARM owned virtual views: protection/unmap/guarded stack ownership currently
   live in `arch/x86_64/mapping_owner.rs`; ARM has additive mapping only. Preserve
   real ARM break-before-make and cache/TLB rules while implementing the shared API.
2. ARM native C++ startup/TLS: the current activation uses x86 ELF IFUNC/FS and
   variant-II TCB assumptions. Wire ARM relocation and actual variant-I TLS with
   TPIDR_EL1, using the existing ARM scheduler context backend.
3. ARM runtime hooks: foreground/IRQ context, retained display redraw, stack
   admission, entropy and a qualified wall-clock anchor. Do not reuse x86's
   reset-relative TSC premise for the ARM counter.
4. Genuine ARM archive derivatives and firmware/device launch handoff: latest
   native browser/interaction archives and no-net firmware proof are x86-specific.
   Rebuild the affected ARM artifacts and connect existing typed input/network.
5. Run the real browser under KVM; measure boot, font load, paint and presentation
   costs. Then prioritize terminal/launcher/settings and component lifecycle gaps.

Native URL editing is implemented and actual x86 captures show Chinese and Latin
editing. Navigation is **not accepted**: retained extended diagnostic
`run.jRE2aija` reports native TLS error 4 on the second request and a C++ failure.
Earlier three timeout runs remain failures. Stop further detailed x86 input
matrices while bringing up the ARM path; do not label the URL/browser work complete.

### ARM owned virtual views (2026-10-27)

Implemented ARM whole-allocation guarded views, RO/RW protection, unmap and
verified VA reuse through the retained Runtime. Fresh Spark3 virt/KVM `pass`
guest `run.KzWg4ioc` exits 0; actual owned-view reads/writes and backing retention
pass alongside the baseline, in 6.443105 seconds from QMP RESUME to SHUTDOWN.
[Evidence](tests/arm-owned-views/README.md). ARM capacity-image compilation also
passes. Source/unsafe-budget review remains pending; no ARM browser or permission
fault acceptance is inferred. Next: ARM libc TLS/startup, runtime hooks and
firmware-authenticated input/network handoff, then genuine browser KVM execution.

### ARM libc TLS boundary (2026-10-27)

Implemented authentic variant-I TLS ownership and separated upstream TCB identity
from hardware TP in shared startup/thread callers. Actual pinned ARM descriptor
verified; focused layout tests and production ARM construction object pass.
Shared x86 browser callers compile. [ADR0093](adr/0093-arm-personality-tls.md).
This is not ARM libc execution: final ELF startup, architecture runtime hooks and
input/network launch authority remain the next integration steps.

### ARM static C++ image startup (2026-10-27)

ARM linker now retains TLS and lifecycle arrays with exact owned LOAD boundaries;
ARM metadata parsing and context TP/SP/FP helpers are implemented. Real linked
TLS fixture tests pass. Fresh KVM foundation guest `run.MbKuxuJV` exits 0 in
6.235571 seconds with the changed linker and existing native checks. ARM scheduler
library compiles with new helpers. [ADR0094](adr/0094-arm-static-image-startup.md).
No ARM C++ constructor/browser execution yet; retained libc has no IFUNCs and
unresolved runtime relocations are rejected until an actual ABI need is established.

### Historical paused ARM runtime-hook checkpoint (2026-10-27)

ARM foreground identity/IRQ-depth checks and retained display redraw are
implemented. Fresh display run `run.hnH7XB9v` compiles and reaches redraw, then
**fails** ordinary PCI claim with `BusMasterEnabled`; no screenshot acceptance.
[Exact checkpoint and resume details](tests/arm-runtime-hooks/README.md).
Next concrete blocker: establish ARM firmware/launch handoff for input and network
without bypassing BME admission. No firmware patch/build has been started.
User requested stopping at this checkpoint until more usage is available.

### Resumed ARM firmware handoff and native input (2026-10-27)

The paused BME blocker is resolved for native input through the existing owned
status-zero/reset/BME-clear admission, with no PCI check bypass. A pinned ARM
AAVMF derivative removes only VirtioNetDxe; actual firmware inventory and exact
Ubuntu QEMU source/ROM evidence are retained in `toolchains/firmware/arm/`.
ARM launch v2 authenticates its own firmware, pristine VARS, Limine and emulator.
QEMU's `-L` retains defaults: the corrected launch pins RAMFB's legacy VGA ROM in
the first directory and uses a fresh CWD, rather than claiming empty `-L` removes
all ROM search paths. Network still requires its own v3 authorization/wiring.

Spark3 KVM `run.MJXwG8xU` input command exits **0**: two native input devices,
13 acknowledged physical QMP inputs, drag/resize and `ab` result, baseline/final
full-raster checks, visually inspected captures and clean acknowledged quit.
Earlier display `run.7cvt5glC` passed before final ROM pin closure; it is narrower
evidence. `run.SEvfiz4w` (read-only VARS copy) and `run.UZznj5XV` (remaining
x86-only QMP gate) remain failed attempts, separate from corrections.
[Evidence and scope](tests/arm-firmware-handoff/README.md).

Genuine ARM browser/library/libc derivatives were refreshed on Spark1; source,
archive member preservation and rooted closure are retained in
`toolchains/cxx/arm-browser/`. This is not a final ARM executable or browser run.
Next: ARM entropy and real wall clock, native network activation, allocator bridge
and final C++ image/TLS/thread startup, then actual browser rendering and measured
Google/Speedometer blockers. Google/search/Speedometer remain **unverified**.

### ARM real HTTPS foundation (2026-10-27)

Spark3 `run.U5yEUlce` network command exits **0** in 6.497917 seconds from QMP
RESUME to clean quit. Real native TCP/TLS/HTTP delivers the nonce-bound HTTPS
response; fresh KVM SMCCC TRNG/PTP supply entropy and wall time. ARM does not
reuse x86's reset-relative TSC premise. The pinned ARM QEMU derivative carries
the existing narrow RX num_buffers correction; guest checks remain strict.
[Evidence](tests/arm-network/README.md). Nine launch tests pass; no arbitrary
origin/Google claim yet.

The first genuine ARM browser final link (`run.YsPj6nXt`) fails on unused libc
sysdep imports retained through coarse upstream object sections. This is not
activation success. Apply the already established genuine fine-section archive
derivative to ARM, retain the failed link, then run the focused startup/render
gate before further navigation work. ARM browser harness scope is explicitly
startup plus one real HTTPS page; it does not repeat the historical IME matrix.

### Genuine ARM Ladybird initial rendering (2026-10-27)

The fine-section libc derivative fixes the earlier final link. Initial runtime
`run.nnlf2dFt` then fails stack protection; diagnostic `run.fy02ZwNN` identifies
Core::System::stat. The Rust personality wrote the x86 144-byte struct into an
ARM 128-byte buffer. Architecture-selected stat layouts and checked field
conversions fix this without weakening the stack guard or TLS. Pinned C header
probes also found three ARM open flags; these are now selected per architecture.
Both header probes, two bounded-write tests and all 17 ARM runtime tests pass:
[ABI evidence](tests/arm-libc-stat/README.md).

Fresh production-archive Spark3 KVM `run.mzQDKysK` passes genuine browser startup,
HTTP200/2782-byte real TLS response, full fixture raster verification and clean
QMP quit in **12.677423 seconds** from RESUME. Parent inspected the capture: page
text, panel, form fields and browser chrome render visibly. This run contains the
stat fix; the subsequently checked open-flag fix is not in that guest snapshot.
No Google/search or Speedometer completion is claimed. Next: native DNS request
resolution and explicit public-origin policy, Google TLS/HTTP/navigation, then
real search and pinned Speedometer3.1. DNS foundation and P-384 certificate
verification have focused remote tests; integration into browser requests is in
progress. Official Speedometer assets are pinned in `toolchains/speedometer/`;
no benchmark has run and no score exists.

### Google HTTPS integration and measured queue blocker

Native DNS resolution now feeds bounded HTTP sessions while retaining the exact
TLS server name. A boot-selected Google policy allows HTTPS443 for google.com
and gstatic.com label suffixes, with the pinned genuine GTS Root R4 trust anchor;
fixture routing remains exact and separate. P-384 verification and incremental
chunked HTTP framing are implemented with focused remote tests.

ARM `browser-google` is a separate diagnostic case, never acceptance based merely
on HTTP or nonempty screenshots. Real Google requests in `run.M36ksHMN`,
`run.1ocYWiSa`, and `run.fsufDyJ2` resolve DNS, validate TLS and receive HTTP200
homepage/CSS/JavaScript data. They remain **failed**: the browser owner aborts
before a visible Google page. Tracked final failure in run.fsufDyJ2 is
`personality/browser-runtime/src/lib.rs:120` (1024 owned captures reached).
The CoreLoop adapter posts redundant native wake captures per upstream event
even when its direct pump drains a whole event batch. Coalescing those wakeups
is the next correction; the queue ownership limit remains intact. A separate
observed HTTP four-session capacity rejection drops a CSS request, so bounded
pending request admission is being added without increasing live sockets.
Google search and Speedometer remain unverified.

The genuine ARM wake derivative06 and bounded queued HTTP admission are now
implemented. All15 HTTP client and7 codec tests pass remotely. Production
inputs06 preserve all76 archives and replace only the genuine CoreLoop member.
Fresh run.mK1VEH0E reaches a later owned-memory failure; run.6Vi5Vz2f identifies
`Manifest(Capacity)`, and run.BlPGJQJo records295 live owned mappings,36766
backing pages,511 lifetime mappings at the512-intention limit. No ownership
check was bypassed. A Google-only1024-intention candidate is undergoing actual
stack-frame validation before guest execution; ordinary/x86 limits are unchanged.

Official Speedometer static HTTPS serving scaffold is ready and tested against
the exact pinned1118-file tree (all32 suites). It has not been connected to an
accepted benchmark guest; there is still no result or score.

The1024-intention build-only stack audit passed (largest affected bootstrap
chain746560bytes under1MiB). Guest run.j2nYPNJx gets past the old manifest limit
but fails libc anonymous backing allocation; run.eKnJdL6h identifies native
FrameError::OutOfMemory requesting86pages. This is a failed allocation, not
a TLS/render acceptance. First576 map operations consume5.202seconds total
(about9ms/map), a measured optimization target after capacity integration.
A separate ARM Google1GiB launch profile and1024-table arena are in preparation;
existing512MiB launches, x86 behavior and all alias/owned admission checks remain
unchanged. Physical free/contiguous extent diagnostics are added for future
allocation failures, avoiding an assumption that every OOM is total exhaustion.

### Visible real Google, with remaining failures

The integrated Google1GiB v4 profile and1024-table arena pass compiled-stack
validation (largest changed bootstrap chain791152bytes). Guest run.JP2PaAzL
visibly renders the real German Google consent dialog over native DNS/TLS/HTTP;
parent inspected the actual RAMFB capture. This is **not search acceptance**.
A large GoogleJS response fails TLS DecryptError and is being investigated
without weakening verification. Physical QMP scroll was acknowledged, then
libc backing allocation failed with FrameError::Capacity:512 allocator extents,
124655free pages and106174pages in the largest free extent. Thus this later
failure is metadata capacity, not physical exhaustion. A Google-only1024-extent
candidate is being checked; other profiles remain unchanged.

Measured1GiB guest mapping time:11.093seconds across704maps (~15.8ms/map);
presentation50.9ms, one native pump13.023seconds. These are observed workload
costs, not benchmark results. No completed search or Speedometer score exists.


### Authenticated response completion and larger ARM working set

A later TLS DecryptError previously discarded plaintext from earlier authenticated
records in the same read. The corrected TLS API exposes only that authenticated
prefix, still fails the TLS connection, and HTTP succeeds only if its strict
framing is complete. Independent ring and custom-client reproduction verified
matching full response bytes/hashes; incomplete responses still fail. Focused
remote TLS/HTTP tests pass. No certificate, name, time or AEAD checks were weakened.

Guest run.ZNUjlWEF then receives the Google JavaScript but reaches1024 mapping
intentions at806 live mappings/96821 backing pages. The Google-only candidate now
uses2048 intentions/extents,1GiB RAM,1024 table pages and a2MiB bootstrap stack.
Compiled affected bootstrap maximum1387008bytes fits2MiB. Worker stacks now have
at least2MiB usable space and require1MiB remaining before mapping; exact owned
admission remains. Ordinary and x86 profiles retain their previous limits.

run.Y0Fs4goA reaches genuine Google DOM title/url/readyState complete, then fails
anonymous allocation after1156 live mappings/134773 pages. This is not search
acceptance. No native frame or owned-map failure accompanies it; a diagnostic
for the separate1024-entry libc anonymous allocation ledger is being verified.
Cumulative mapping cost37.147seconds across1920 operations remains a major
measured performance blocker. Increasing timeouts is not the remedy.

The same run proves a real font-selection defect: Sans resolves to Mono despite
valid proportional Liberation Sans assets. FcNameParse treats the hyphen in
sans-serif as pattern syntax. Genuine derivative09 uses Fontconfig's literal
FC_FAMILY API, preserving matching/substitution/fallback. Its source/archive
provenance is pinned and adopted; fresh guest rendering verification is pending.
Official Speedometer3.1 static HTTPS serving and native result observation are
ready, but no completed Google search or Speedometer result exists yet.


Fresh run.DsdQ6dHk verifies derivative09 in the real guest: Sans/default is
Liberation Sans (i4.734375 versus W20.125), and the parent inspected the visibly
proportional Google consent dialog. This font defect is corrected. The run still
fails: explicit diagnostic confirms the1024-entry libc anonymous ledger fills.
A Google-only2048-entry ledger now matches the existing mapping capacity; native
limits and exact allocation/free ownership remain intact. Physical scroll input
was sent and acknowledged, but successful consent/search interaction is unverified.


The2048 libc-ledger integration initially failed to compile in run.WLQOxhVj
because its exported activation still selected1024. Both now share the same
profile constant. Corrected run.nV23fbyw remains alive for the full120-second
diagnostic, receives Google DOM complete and exceeds2240 lifetime maps without
the previous ledger fatal. Search is still unverified; QMP keyboard/pointer
ACKs alone did not establish rendered interaction. Input delivery diagnostics
are included in the next run. Wheel events are not represented by the native
input API; wheel ACKs must not be interpreted as browser scroll support.

A bounded mapping optimization now clones the private validated manifest rather
than rebuilding it with quadratic prior/prior alias checks. Exact removal keeps
survivor order; new requests/replacements receive unchanged validation. Every
page-table inspection/readback remains. Sixteen focused remote checks pass,
including2048-entry and actual-store owned-alias transitions. Actual guest
performance comparison is pending; no speedup is claimed from tests alone.


### Real search navigation and official Speedometer first load

run.U6eSpvMr confirms physical Ctrl+L and address typing through native event and
completed dispatch evidence. The typed Google search URL /search?q=aluminos is
accepted, receives realHTTPS200 and complete HTTP body, then the actual DOM moves
to titleGoogle Search and that search URL. It fails before visible result
acceptance:128-page allocation OutOfMemory with1629 extents,2688 free pages and
126-page largest free extent. The1GiB profile is genuinely exhausted. A2GiB
profile with2048 table pages is being compiled/audited, preserving ownership and
all other bounds. Manifest cloning alone has little effect:~36.9seconds/1920maps
versus~37.5seconds before; differing network content prevents a controlled
benchmark claim. Whole-tree validation remains the main structural cost to time.

Official pinned Speedometer3.1 run.S0uZERLv visibly renders its start page from
the1118-file authenticated HTTPS server. It cannot start: required statistics,
tests and metric-ui modules receive native Capacity because the fixed fixture
route still uses immediate four-session admission. The queued public-DNS path
was not used. Bounded fixed-route queuing is being implemented, with the same
four live connections, stable IDs, deadlines and terminal ownership. This run
is failed/unverified, with no benchmark score. Screenshot and serial excerpt
are retained under tests/arm-speedometer/evidence/first-load/.


User direction: target official **Speedometer2.0**, replacing3.1 for acceptance.
The3.1 failed load remains historical evidence. The exact official2.0 subtree,
assets and native result contract are being pinned separately; no3.1 result
will satisfy the revised goal. Fixed-route queuing is implemented and focused
remote tests pass; diagnostic fixture wiring now uses it without changing the
ordinary fixture or increasing live connections.

The audited2GiB/v5 profile runs in run.zlviN4vV, but still times out without
search acceptance. It remains alive, with1984maps taking66.3seconds total and
~36.7ms last-map cost. The growth versus1GiB reinforces whole-memory validation
as a blocker. ARM phase timing is being added through the existing initialized
timer owner, retaining every validation and publication operation.


Official2.0 is pinned to WebKit commit67c14ad5dc159daa71b48d3a5a6d354edd87d7b2,
Websites/browserbench.org/Speedometer2.0 subtree:563 unmodified files,16,034,159
bytes; core files exactly match browserbench.org's published2.0. Full manifest
SHA25672aaeb45e871aacc65a3cc062254be8f6c23a4cb5f8e201f86292d18b8415c2f.
The2.0 owned server/harness tests pass on Spark3, including real HTTPS index hash
and child cleanup. Genuine ARM derivative10 replaces only entry.o to observe
2.0's own ten measured records after #summarized-results.selected, requiring
16 suites/480 completed steps/default runs/min. No benchmark callbacks, clocks,
assets or scores are replaced. Actual guest execution is next; no result yet.


Speedometer2.0 run.kxfyAgIF loads correctly and begins the genuine VanillaJS
TodoMVC workload after physical Start Test click, with realinput/dispatch/QMP
and rendered workload evidence. Required module Capacity failures are corrected.
It does not complete within120seconds; no score exists. At1408 allocations,
mapping alone costs46.55seconds. Measured per-map phases are approximately
4ms reservation/vacancy,10ms preflight,13ms publication validation/TLBI,4ms final
root inspection. These repeated full2GiB4KiB-table scans are a demonstrated
bottleneck, not an assumed timeout problem. Investigation now targets standard
large static RAM leaves while preserving4KiB owned mappings and all validation;
no reduced-check or benchmark-shortening workaround is accepted.


The next measured-performance correction is opt-in2MiB static ARM Normal/RW RAM
leaves in the final Google/Speedometer bootstrap tables. Defaults, x86,
transition mappings and4KiB owned mutations remain unchanged. Generic builder
and fresh verifier support and strict ARM descriptor/span validation are being
implemented together. Blocks must remain wholly inside one uniform manifest
intention, with aligned complete physical backing; holes and attribute
boundaries remain4KiB. No inspection, alias policy or actual-root readback is
being skipped. This capability is not yet tested or accepted in the guest.


run.pRvxOtKe verifies959 actual2MiB bootstrap descriptors,138 table pages and
5554964KiB-equivalent mapped pages; all owned-view smoke stages pass before
native browser start. Speedometer2.0 renders and progresses into later suites.
Early map cost falls from~28–31ms to4–5ms. It still fails to complete the120s
window: at857 live mappings/88889 pages, maps reach~10ms again. Scanout is
~0.85ms, composition~5.2ms; total presentation~27–32ms also includes foreign
frame release/lifetime work. It would be incorrect to bypass framebuffer cache
maintenance based on the earlier aggregate80ms observation.

The next bounded verifier optimization keeps every fresh descriptor read and
exactly compares contiguous4KiB canonical ARM leaf encodings within one uniform
manifest span. It uses no hash, retained hardware snapshot or skipped root/
publication check. Default/x86 paths remain unchanged. Implementation and tests
are in progress; no further speedup is claimed yet.


The canonical4KiB verifier now passes38 focused remote checks, including fresh
exact-once descriptor coverage and corrupted/boundary/ancestor cases. The final
Google/Speedometer ARM encoder opts in; transition/default/x86 do not. Candidate6
integrated build run.0c0HKbKV passes: MAP/EXTENT/anonymous ledgers4096, bootstrap
and workers4MiB, remaining-stack guard2MiB. Actual bootstrap chain2,504,528 bytes
fits4MiB and browser metadata1,381,744 bytes fits2MiB. This addresses measured
Google search MAP2048 exhaustion in run.MxS0uTZm; visible search remains unverified.

Speedometer2.0 result retention now validates and saves the native page's original
complete ten-iteration JSON, requests a final guest screenshot and shuts down
through owned QMP. Four focused remote tests pass; their results are synthetic
parser fixtures, never benchmark scores. Classification remains unverified until
actual guest completion and rendered review. A600-second guest experiment follows
the measured static-block improvement and canonical verifier change; no score
or further speedup is claimed before observing that run.


run.k3L81PIC fails before browser resources: canonical bootstrap verification
(148 runs) and owned-view smoke pass, but the initial owner stack fails admission.
The previously omitted setup frame is3,558,496 bytes (enter7,344), leaving less
than the retained2MiB mapping guard on a4MiB owner stack. The Google/Speedometer
initial owner is now8MiB; worker4MiB and mapping guard2MiB remain unchanged.
This correction requires a fresh guest run; the failed run has no benchmark score.


run.lhh9mwig successfully starts with8MiB owner, renders the official2.0 page,
and advances through all16 first-iteration suites (Flight46/480 visible). Early
maps cost~2ms, but at~2300live mappings grow to~16ms. At11648maps the cumulative
map cost is144.64seconds. The next iteration fails TLS FailedToGetCurrentTime:
the ARM wall-time API incorrectly expires when realPTP exceeds launchstamp by
300seconds. Original failure retained; the stalled guest was explicitly stopped.
There is no completed benchmark score.

An owned clock now validates launch freshness once, compares each freshPTP read
against elapsed monotonic time with the existing300second drift bound, and
returns only actualPTP time. Browser/C++ callers use that owner; bounded network
smoke retains its existing API and x86 retains its prior clock policy. Seven
focused injected-source tests plus an actualARM no_std compile pass remotely;
long-lived guest TLS verification remains pending.

A separate transient sorted table-identity index replaces quadratic duplicate
scans and linear child resolution. All fresh physical queries, descriptor reads
and three publication inspections remain.36 focused checks pass; current
TABLE2048 index metadata is16,392bytes (MAPcapacity4096 is independent). An
integrated frame audit precedes guest adoption. No additional speedup claimed yet.


Candidate7 integrated build run.jMIfhXtV passes with ownedclock and sortedidentity
index. Actual bootstrap bound2,576,768 bytes fits4MiB; mapping metadata1,453,984
fits2MiB guard; startup plus metadata5,019,904 fits8MiB owner. Bounds include
8KiB for bounded sort recursion. No guest result is implied by this build audit.


Google search is manually verified in genuineARM run.K7c6OXtr: homepage consent
renders; physical address input performs realHTTPS search?q=aluminos; Google's
script loads the results document, and scrollbar drag plus Reject all dismisses
consent. Actual guest screenshots show Google query/results, links, snippets and
images (FacebookAluminos, WikipediaAluminium, ShopAluminos). Evidence is in
tests/arm-google/evidence/search-visible/. Optional telemetry failures remain;
not everyGoogle feature is accepted. Parent explicitly stops this diagnostic
guest after visual verification; automated classifier remains unverified.
Speedometer2.0 full ten-iteration completion is still outstanding.


run.ryuZmDUA demonstrates realTLS continuing beyond the previous five-minute
failure: actual guest55/480 in iteration2, HTTP200 continuing353.87seconds after
relocations, no clockfailure. It is incomplete. Mapping remains the measured
bottleneck:13248maps cost156.95seconds, last18.1ms at2502live/298214pages.
A per-inspection sorted immutable VA-intention index now passes15 focused
checks while retaining every fresh descriptor/identity read. Integrated stack
audit is pending; no speedup for that index is claimed yet.


Candidate8 integratedSpeedometer build run.18ikWSGL passes: bootstrap bound
2,627,984bytes, metadata1,505,200bytes and startupplusmetadata5,071,136bytes
fit4MiB/2MiBguard/8MiBowner respectively, including bounded sort allowance.
run.ryuZmDUA was explicitly stopped incomplete after its clock/progress evidence
to test this measured-bottleneck correction in a fresh run. It has no score.


run.GoW2cLNb improves VA lookup cost and advances into iteration3 (~100/480),
then fails map83pages with ARM extension preflight table/write capacity.
Last successful20480maps total142.09seconds; failure20534maps/live2955/348192pages.
Clock remains valid. This is a distinct failed run with no score. Investigation
identifies the inherited128-entry retired-VA-hole ledger as a likely source of
virtualhighwater/tablegrowth under thousands of live allocations; diagnostic
forgotten-hole/tablecount instrumentation is being exercised before correction.


Diagnostic run.h1XevtdL confirms retired-VA-hole loss: first forgotten hole near
2304maps,256forgotten by3584; table count grows193@256maps to644@6400maps.
The inherited128-entry ledger forgets safe-but-reusable holes while thousands
of owners are live. Focused numeric churn tests reproduce this:512maxlive owners,
32rounds,128entries lose4096holes and growhighwater4608pages;4096entries lose
none and reuse512pages. Actual Google ARM profile now matches the hole ledger to
MAP_CAPACITY4096, including all successfully mapped owner kinds (each needs an
intention), while TABLE2048 stays unchanged. Default/x86 behavior is preserved.
This does not reclaim old lost holes or guarantee absence of all variable-size
fragmentation; fresh guest and actualstackaudit remain necessary.


run.h1XevtdL reaches2048forgotten holes and1377tables by13056maps while only
2431owners/278960physicalpages remain live, confirming avoidableVAhighwater.
It was stopped after diagnostic evidence; no score. Candidate9 build
run.I453ahQe with4096free-hole entries passes actualframeaudit: bootstrap
3,008,928bytes fits4MiB; metadata1,505,216 fits2MiBguard; startupplusmetadata
5,071,152 fits8MiBowner. TABLE2048 is unchanged. Freshfullbenchmark is next.


run.H020fxw2 verifies the hole-ledger fix: noforgottenholes, about1002tables
through24576maps, reaching122/480. It then fails genuinephysicalallocation:692
pages requested,17560free,largest488; the finalreported liveworking set is3489
mappings/418716pages. This is a newphysicalOOM, not page-table exhaustion.
Evidence: tests/arm-speedometer/evidence/2.0-physical-oom/. No score.

A concrete platform allocation overhead was found in genuinefrg sharded_slab:
without aligned_map_policy, every backing overallocates up to256KiB to align an
interior pointer. An exact-size aligned nativepage API now preserves affine
leases, zeroing, root/publication checks, pins and exactfree, with numericaligned
VA placement retaining alignmentgaps asfreeholes. Six alignedrange tests plus
threechurn tests pass remotely;21runtime/ABI checks pass, withARM/x86 header
compilation. Genuine inputs11 rebuild all50allocator-header consumers (49 changed
members) consistently and the allocatorbridge;75Ladybird archives remain byte
identical toinputs10. ARMstat128-byte selection and fine04flags are verified.
Activation now pins inputs11 and its rebuilt bridge. Integratedstackaudit and
actualalignedguest access/fullbenchmark remain pending. See ADR0095.


Aligned candidate10 first build run.dHhIz2z8 passes, but sourcepolicy finds new
neutral-kernel archdispatch plus unregistered focusedtest budgets. Corrected
source uses arch-owned Layout::aligned capability construction and exactbudget
registration (no exemptions). Fresh run.N0sxPeFI build and same-snapshot
arch-check bothpass; firstpolicyfailure remains retained separately. Actual
bootstrap bound3,009,168bytes fits4MiB, aligned metadata1,506,528 fits2MiBguard,
startupplusmetadata5,072,464 fits8MiBowner. Nativealigned guest/fullbenchmark
now runs with the same2GiB RAM profile and inputs11.


run.ypGlVXYJ verifies the actualaligned mapping smoke: exact12288bytes at262144
alignment, volatilewrite/read, unmap/backingcheck and addressreuse. Genuine libc
reports its firstaligned lease262144bytes/alignment262144. At~26/480,6400maps
and1955live mappings use111545physicalpages (~436MiB), versus218130pages
(~852MiB) at6080maps/1859live in the priorunaligned run atthatstage. No GC or
benchmark callback was changed. The run later fails physical partition metadata
capacity:4096 extents,224153 freepages/largest206151, requesting19pages.
Visible Flight-TodoMVC143/480; lastsample27968maps/3744live/214855pages. Both leased and free fragments consume
entries, so EXTENT4096 is insufficient even below MAP4096. No completedscore;
evidence tests/arm-speedometer/evidence/2.0-extent-capacity/.


Candidate11 increases only Google ARM physical partition metadata to8704
(2*MAP4096 plus512 bounded headroom), accounting for both leases and free
fragments. Integrated build and frozen source-policy check pass inrun.fBkQZJbU.
Actualbootstrap bound3,230,352bytes fits4MiB; metadata1,506,528 fits2MiBguard;
startupplusmetadata5,072,464 fits8MiBowner. RAM2GiB, MAP4096, tables2048 and
benchmarkdefaults remain unchanged. Newguest run.gWD2XSAH loaded official2.0
and received physical StartTest input; completion remains pending.


run.gWD2XSAH passes prior physical partition failure then stops at144/480:
ARM preflight Manifest(Capacity), tables620/2048, request19pages,3872live
anonymous mappings/225239pages/29340cumulative maps. MAP4096 is the new limit.
Pinned upstream GC and frg retain freed blocks/chunks, and actualserial shows
reclamation; live anonymous mappings do not imply liveJS objects. Aggregate
GC/livebytes/cache measurements are next before changing retention policy or
capacity. Evidence tests/arm-speedometer/evidence/2.0-manifest-capacity/. No score.


Diagnostic genuine inputs12 adds allocation-free bounded GC/frg counters;
50libc headerconsumers+bridge rebuilt consistently, GCHeap.cpp only,74archives
unchanged. run.fMEtMYys actualguest confirms GC runs and collects:73collections
with19MiB livecells/2797cached16KiBblocks; at177collections live7.6MB/cache7251,
while frgslab backing reached508MB. Layers overlap and must not be summed.
A concrete pinnedfrg defect is now source-proven:32768byte slabobjects have only
7slots per256KiBchunk, but reactivation requires8frees in allpaths. Fullyfreed
inactivechunks cannot be reused. A focused actualfrg reproducer and capacity-
aware reactivation fix are being prepared; noGCthreshold/cachepolicy change.


run.fMEtMYys ends at144/480 onManifest4096:3867live mappings/219216pages,
30145cumulative maps,tables618. FinalGC375 reports10,863,184livecellbytes and
8865cached16KiBblocks, so missingcollection is ruled out for this run. The
actualfrg counting-policy test reproduces unbounded32768chunkgrowth with12;
13reusesonechunk through16rounds forowner,remote andmixed3/4+4/3frees, with
remaininglivecontents intact.16384class retains threshold8 under bothversions.
Genuine derivative13 rebuild is inprogress; next acceptance is actualguest.


run.7nbr7Tub actualguest verifies reducedslabgrowth and passes144/480, reaching
185/480 with2347live mappings/138559pages,tables480. Genericnative-threads fatal
replacesallocatorfailure. Backend retains64TLSrecords untilcomponentquiescence;
finitequarantine exhaustion is suspected and will be verified by stage/count
diagnostics plusactual65thallocation afterGoogle-only256record expansion.
Default64 andTLSownership/reapcontract remainunchanged. No score.


Threadquarantine candidate12 build run.zZm5zjwC and frozenarch-check pass.
Google-only256records preserveTLSquarantine; activeTASK_LIMIT64 and runtime
registries unchanged. Specific AllocateTcb848/PrepareStack928/Clone832/stack336/
diagnostic256byte frames fit retained2MiBmappingguard; startup3558496unchanged.
New run.vyFjD4ys starts genuine13archiveguest and physicalStartTest. Precise
threadcounts now log powersof2 and65crossing; previousgenericfatal is notyet
causallyaccepted untilactualcrossing. FulldefaultSpeedometer2.0 stillpending.


run.vyFjD4ys actualguest crosses64/65 lifetimeTCBrecords and reaches195/480:
65used=62quarantined+2livehandles+1prepared. Prior64recordlimit would reject
thisallocation; the old185/480failure is now diagnosed. AllquarantinedTLS remains
retained; noearlyreuse. Memory2274live mappings/137555pages, nofatal.
Evidence tests/arm-speedometer/evidence/2.0-thread-quarantine/. Fullscorepending.

Comparison correction: retained Linux compile_commands.json.gz contains a later
`-march=native` overriding `-march=armv8-a`; Linux also uses libstdc++, versus
native libc++19.1.1. Same engine revision/resources/compiler version is not an
identical effective C++ build. Preserve30.49 as the observed Linux system result,
but do not attribute the full remaining gap to OS implementation. A controlled
code-generation/library comparison is still needed. No reference was weakened
or result replaced to improve the apparent native score.


OS continuation: private Arm SIMD copy candidate passes host correctness but
regresses some overlapping moves33–54%, so scalar production remains. Actual
frg/glibc1..512MiB working-set matrices favor frg; next-node prefetch only
confirms a narrow allocator-only gain and is not adopted. Constant initialization
of the empty allocator facade and three-TU libc LTO are isolated next candidates,
with native correctness/performance gates pending; Ladybird remains unchanged.
Linux hardwareprofile run returns29.09 but zeroPMUsamples; CPU-bound pilot
confirms counters0. A verified timer-sampling correction is running separately.

Linux timer-sampling correction completes29.98/all480steps with30known Inferno
errors. Evidence toolchains/linux-comparison/evidence/profile-cpu5-02 retains
29214 CPU-clock samples and actual result image; the prior29.09/zero-hardware-
sample attempt is separate. Whole-window profiles contain unscored cleanup/idle,
so their percentages are not predicted scored gains. Reference remains30.49.
Constant allocator run.nau8Gj1S and libc LTO run.7qNQm8xK each pass468native
allocation samples, debug/API checks and allfour modes' cross-thread frees.
LTO smoke affinity was applied after its diagnostic; timing is not a controlled
CPU5 comparison. Production osruntime05 fullSpeedometer is running separately;
all74Ladybird/dependency archives remain byte-identical. No default promotion.

run.WMpmUxec/osruntime05 completes26.96 with480/480steps and30known Inferno
errors on Spark3CPU5, onevCPU8GiB. Actual finalrender verified; rawresult/config
and QMP evidence in tests/runtime-performance/allocator/evidence/lto-speedometer01.
This candidate adds constantfacade+libc-onlyLTO beyondruntime03;74engine/dependency
archives unchanged. It remains belowLinux30.49; no precise causal percentage
claimed fromonepair. Native mixedworking-set diagnostic is next.
Mimalloc2.5.2 hostprobe passes57processes: mixed wins/losses, no automatic
replacement. Symbolscan supports a libc+OSbridge-only replacement boundary; an
isolated nativeprimitive/lifecycle prototype is being prepared before activation.

run.ukHblDZW/osworking01 passes32nativeworking-setcells/96samples with exact
checksum14311496671761433851; controlledCPU5evidence retained. A LinuxVM run of
the exact diagnostic body also passes, with actualfrg directpool often faster.
Initialhostcontrol-O3 differs native-O2/freestanding flags; separate matchedflag
O2/O3 controls are being run before attributing the difference toOSpageplacement.
Native mimalloc prototype run.xJlZDAFG fails firstallocation(status1,maps0);
failedrun retained separately, no publicallocatorreplacement or acceptance.
Next: preciseprimitivefailure diagnosis and matchedLinux/nativecostanalysis.

ADR0106 removes the inherited28MiB ARM whole-mapping limit in favor of the
retainedtable-store upperbound, preserving248page/256write transactions and
exact ownership/quarantine. Backend/fileplanner use architecturecapacity; x86
retains7168pages. run.wKbcG1ri sameosmidiag02 artifact nowpasses32MiBsegments
and128MiBcontent/exactrelease. Additional64MiBmmap test run.ISNdM993 catches a
second28MiBcap inlibcVMpersonality(status31); correctedpersonality bounds
representability anddelegatesresourceadmission. Correctedhosttests15pass/source
policypass; finalnative64MiBprotect/retire runpending.
x86CXX build run.HLtdXQay passes; fullbrowser buildrun.sd8aVitD isblocked by
preexisting entry.cpp provenancepin mismatch, notaccepted orsilentlyrepinned.
A hostRAMbackingconfound isretained: long-livedLinuxQEMU isalmostallTHP while
freshnativeQEMU mostly4KiB. Do notattribute allmatchedallocatorcostgaptoOS or
claimVMtuning asOSimplementation improvement. Linuxreference30.49 unchanged.

run.KwnnMdyl/osmiviews03 passes64MiBwholeview RW/RO/RW andexactunmap, checking
bothends ofall16384pages, plusallocatorlifecycle/128MiBcontent/release. ADR0106
largeownedviewcapability acceptedattheseevidencelevels. No Speedometergainclaim
forcapacity alone. Anisolated full-libc allocatorcandidate isnext, withallinline
facadeconsumers andOSbridge rebuiltconsistently; enginearchives stayfixed.

Isolated publicallocator candidate osmireplace01 rebuildsall50actual libcinline
facadeconsumers+OSbridge consistently. Other74engine/dependencyarchives remain
byte-identical; symbolscan leavesgetMemoryPool onlyinprivateallocator definition
andexplicitdiagnostic hook. Privatekey/mutex bootstrap delegates toexisting
mlibc operations without prematureGlobalConfig lookup. However run.oHzsrIaZ
fails inC++constructors beforeentry; notaccepted. osruntime06(noninstrumented
replacement) isbuilt butnotrun. Diagnosticinitialization-stage candidate isnext;
workingosruntime05/26.96 remainsseparate.

Replacement diagnostic run.IqFHtl3c reaches constructor101 and
`_mi_auto_process_init`; its first private mutex lock/unlock succeeds, then
startup aborts before key creation. Evidence is retained separately in
`tests/runtime-performance/allocator/alternatives/replacement-diagnostic-failed02`.
The fixed negative purge-delay string reaches libc numeric parsing before its
locale constructors. The next candidate configures the same four fixed OS
allocator options through mimalloc's numeric setters before initialization.
This is an OS startup dependency correction, not a Ladybird change; native
replacement acceptance and a new application measurement remain outstanding.

Corrected candidate osmireplacefix03 in run.yuxzxl6u completes constructor101,
all 468 allocation samples, API/debug checks and cross-thread frees. Genuine
Google HTTPS navigation, consent rejection, search for `aluminos` and scrolling
are exercised with QMP input and inspected guest images. Evidence is retained in
`tests/runtime-performance/allocator/alternatives/replacement-native03`.
The fixed-policy numeric setter correction removes the observed startup failure.
Production osruntime07 has the same correction without diagnostic hooks; its
first full Speedometer run is pending. All 74 engine/dependency archives remain
unchanged; public allocator performance is not yet accepted.

Production osruntime07 in run.9VqqjsKt completes **27.94**, all 480 steps,
10 iterations/16 suites, with the same 30 known Inferno errors. Actual final
render inspected; raw result/configuration, QMP and CPU5 affinity retained in
`tests/runtime-performance/allocator/alternatives/replacement-speedometer01`.
No allocator diagnostic hooks or perf sampling were active. This improves on
the retained 26.96 run but does not exceed Linux 30.49. A matched native
working-set diagnostic now compares the replacement with the private frg pool;
the next implementation decision remains measurement-driven. No default artifact
promotion or engine changes follow from this single score.

Six-unit allocator/libc LTO candidate osruntime08 completes27.71 in
run.t9rpeCx5 (480steps, same30knownerrors); its small exported allocator path
also regresses. No demonstrated improvement over27.94; keep it experimental.
The controlled replacement working-set run.TcZNRv2K passes32cells/96samples;
large random allocation still favors privatefrg, despite the browser result.
An earlier late-affinity diagnostic is retained separately. Native clock
calibration passes256pairs/15loops, median144ns consecutive calls and about140ns
per call in long loops; the matched LinuxVM gives16ns/22ns. Warm timing-envelope
cost is too small to explain the whole working-set gap; no cold-path claim.

ADR0107 adds ARM2MiB ELF placement and exact-permission immutable bootstrap
RO/RX blocks.42focused memory tests, both4KiB/2MiB ARM C++ fixtures, and the x86
linker fixture pass. run.8s1hrvJK proves aligned physical placement but fails the
old4KiB-only C++ parser; retained separately. After bounded parser correction,
run.NcoUNqqA verifies19RX/67RO/4060RW blocks, allocation/TLS/thread checks and
browser startup, genuine Google HTTPS/search and physical scrolling.
run.Mlnea9xg completes480steps at28.00; no significant improvement over27.94
is established, and Linux30.49 remains unmet. General ARM platform activation
passes foundation run.uvmXPCzq.
Dynamic owned mappings/BBM and all74engine/dependency archives remain unchanged.

Fresh-zero interface correction: the mimalloc primitive now reports the existing
AnonAllocateAligned zero guarantee. No extra zeroing or engine changes.
run.c60ivhhy passes actual dirty/free/reallocate full-range checks at4KiB/256KiB
alignment, calloc reuse, cross-thread cleanup and large owned-view checks.
Monotonic clock reads no longer wrap existing Host admission in an unnecessary
outer IRQ token; context admission and actual stable hardware counter remain.
run.no4mUeL4 passes256pairs/15loops, about77ns/call versus140ns before; no cold-path
or application-score gain is inferred from that microbenchmark.

ADR0108 adds general ARM whole-owned2MiB mappings, separate from static image
blocks: exact-size physical/virtual alignment preference with fallback, retained
L3 preservation, actual-granularity protect/unmap, unchanged BBM/quarantine.
28focused memory checks pass on Spark2; source-policy correction passes separately
from its failed first attempt. Initial guest smoke incorrectly expected promotion
of a retained L3 table; failed runs remain separate. Corrected run.ujP8utBK passes
actual mixed block/page protection, backing, retirement and display checks.
run.CBenmqJo passes browser allocation/thread/large-view checks and actual
Google HTTPS search/scrolling. run.zCsHK5ah/osruntime09 completes480steps at28.42 with actual rendered
completion verified, up from28.06 but below Linux30.49.

run.ulUksOPr/osruntime09 completes genuine Speedometer2.0 at28.06, all480steps,
with rendered final screen verified. This includes the clock/fresh-zero fixes but
precedes runtime owned-block activation; Linux30.49 remains unmet.
