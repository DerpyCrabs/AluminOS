# Independent SMP architecture review — 2026-10-28

Reviewer: independent `smp_audit` agent, not an implementation author. Scope: current uncommitted ARM SMP implementation, new modules and ADRs 0115–0117. **Disposition: changes are not ready for full six-stage acceptance or ADR acceptance. Three blocking findings remain below.** This is a source and retained-evidence review, not a new independent guest acceptance run. No implementation changes or spark-3 builds/guests were performed; official measurements were in progress.

## Method and limits

Reviewed GOAL.md, current ARCHITECTURE.md/ROADMAP.md, HACKS.md, ADRs 0019, 0034, 0073, 0096, 0097, 0108, 0113 and drafts 0115–0117. Historical append-only documents were consulted for relevant contracts; this report does not certify every historical checkpoint as current. Reviewed the diff and sampled ten nontrivial Rust files reproducibly using Python `random.Random(20261028).sample(sorted_candidates, 10)`; candidates were changed/untracked Rust files of at least 50 lines, excluding paths starting with tests/ or xtask/. Sample:

1. services/native/src/lib.rs
2. arch/aarch64/mapping_owner.rs
3. kernel/build.rs
4. arch/aarch64/irq_local.rs
5. kernel/src/worker_panic.rs
6. arch/aarch64/smp_probe.rs
7. kernel/scheduler/src/tests.rs
8. arch/aarch64/context.rs
9. kernel/src/smp_record_probe.rs
10. kernel/src/thread_smoke.rs

Also examined Homes, wait/wake, executor wake, thread records and personality lifecycle, browser SMP/owner/services/surfaces, Host, heap/frame ownership, shared mappings and retirement, AP assembly/admission/idle, personality memory ledgers and boundary admission. Per-file edit counts since the last audit are unavailable for this long uncommitted change; broad high-risk inspection supplements the random sample, but cannot certify the “every file touched more than five times” historical requirement.

Local `python3 scripts/arch-check.py` passed. No new benchmark numbers were generated. Frozen adapter sources were inspected read-only on spark-2. No Ladybird/dependency archive changes appear in the reviewed diff; retained candidate provenance is not a substitute for an independent byte-by-byte hash verification of all remote archives.

`git remote -v` is empty. No external issue tracker was available/configured. The following entries are local issues tagged **arch**; they have not been filed in an external tracker.

## ARCH-SMP-001 — Production secondary-worker panic is not isolated

**Blocking; tag: arch.** The passing owned-panic fixture is real but is not enabled for the full browser candidate. `kernel/src/main.rs:109` gates worker_panic on `test-smp-foreign`; the browser SMP feature chain in `kernel/Cargo.toml:14` does not enable that feature. `kernel/src/component_runtime.rs:39` dispatches to that boundary only under the test feature. Otherwise panic sets the global PANICKING flag, and an outside-boundary panic reaches fatal (`component_runtime.rs:43–49`). Without a FATAL context, fatal halts the current CPU (`component_runtime.rs:54–71`, `arch/aarch64/mod.rs:79`). Every CPU's native task admission consults the same global flag (`component_runtime.rs:19–24`). A production AP panic therefore does not provide an explicit worker terminal result while allowing other CPUs to continue normally.

The fixture in `kernel/src/worker_panic.rs:31` deliberately covers one owned Rust operation. Its catch/drop/normal-return path at lines 68–94 proves that operation can unwind its owned allocations and return through the existing pthread machinery. It does not establish arbitrary worker, foreign-frame, or component failure recovery. There is no claim here that a foreign exception was actually observed.

Required resolution: define and implement the precise production failure boundary, then inject a failure into that actual path. A minimal sound boundary can cover owned native Rust operations, entered outside kernel locks, unwinding all owned Rust frames before returning an explicit failure through the actual foreign callback/pthread cleanup and join path. It must not unwind through generic C++ frames. Merely clearing PANICKING or abandoning a Task via scheduler exit can strand locks, foreign state and libc join bookkeeping and is not a fix. General failures require a larger quiescence/cancellation or explicit fail-stop contract; full restart can remain out of scope, but the narrower fixture cannot silently stand in for the requested worker-termination guarantee.

## ARCH-SMP-002 — Ordinary console contention terminates a healthy browser

**Blocking correctness defect; tag: arch.** `kernel/src/browser_guest.rs:78–87` uses a try-acquire CAS to exclude mutable Console access. This protects aliasing, but `output` treats a busy console exactly like an output failure (`browser_guest.rs:119–127`) and invokes global failure/board exit (`browser_guest.rs:89–95`). Direct diagnostic writers use the same console without the personality runtime state lock (`browser_guest.rs:102–106`, `:129–143`). For example, successful TCB creation emits a diagnostic (`kernel/src/personality_threads.rs:173–184`, `:315`). A peer can concurrently write diagnostic stdout through `kernel/src/personality_backend.rs:779–787`. The personality state lock serializes its own writes (`personality/libc/runtime/src/boundary.rs:134–146`), not direct native diagnostics.

A legal interleaving is: CPU A holds console for a native diagnostic; CPU B executes ordinary foreign stdout; CPU B's CAS fails; the whole guest exits. This is a source-established interleaving, not a reproduced guest failure. Local IRQ masking cannot exclude the peer.

Required resolution: distinguish optional/reentrant emergency diagnostics from normal foreground output and give normal output a cross-CPU serialization policy without callbacks, scheduling, or IRQ lock acquisition inside the console critical section. Add a focused guest that deliberately overlaps a held diagnostic console with peer stdout and shows continued progress. A passing benchmark that happens not to hit this race does not close it.

## ARCH-SMP-003 — Named service-role parallelism is narrower than the objective

**Blocking full-objective acceptance; tag: arch.** Fixed affinity of existing child pthreads is implemented (`kernel/src/thread_affinity.rs:10–22`), with owner on CPU 0 and child distribution over other admitted CPUs. That alone does not place each named service on a worker. Browser state access asserts the owner (`kernel/src/browser_owner.rs:350–354`); poll calls that state (`:408–413`). The state owns the native Manager and NativeNet (`kernel/src/browser_services.rs:30–40`) and performs manager/device polling there (`:225–231`). The inspected frozen `Libraries/AluminOSBrowser/ImageCodec.cpp:20–34` asserts owner context and queues decode back to the owner; it creates no decoder pthread. The retained `tests/runtime-performance/smp/frozen-capture-contracts.json:73` acknowledges owner-local decoding, while its role evidence remained incomplete at review time.

Thus parallel existing workers/raster is meaningful but does not demonstrate the requested off-owner network/TLS, request-service and decoding policy. Do not rename owner callbacks as worker placement. Resolution requires actual role/CPU evidence and any feasible ownership relocation within the immutable-archive constraint, or an explicit user-approved scope adjustment. The auditor does not authorize changing frozen Ladybird sources to make the original premise true.

## Surface publication and display observation

Reviewed beyond the metadata mutex. `kernel/src/native_surfaces.rs:56–81` rejects a second writer and rejects image acquisition while Writing. `ui/scene/src/surface.rs:59–75` recovers writable storage only through `Image::try_into_frame`; `ui/scene/src/lib.rs:308–309` uses `Arc::try_unwrap`, so retained scene readers prevent write reacquisition. Finish publishes the frozen image under the registry lock. CPU 0 takes the Image and moves it into the desktop scene before rendering and synchronous scanout (`kernel/src/browser_owner.rs:555–566`, `kernel/src/browser_services.rs:253–256`, `kernel/src/acpi_host.rs:667–674`). Acquire/release of the registry lock publishes prior producer writes; the scene's Arc lifetime, not merely the metadata lock, protects the pixel interval during rendering. No overlap defect was identified in this chain, conditional on the frozen foreign producer obeying begin/finish and no-write-after-finish.

The implementation author reported incomplete white rectangles in intermediate native4 TodoMVC captures while the benchmark was running. This audit neither diagnoses those pixels as a race nor certifies them as normal rendering. They require retained capture/sequence inspection before any claim of visually clean benchmark execution. Static Google captures alone do not settle intermediate-frame correctness.

## GOAL §6 checklist

1. **Native transport:** no new byte pipe, message bus or protocol-version transport found. Scheduler handoff transfers Send ownership through SpawnTarget/Homes (`kernel/scheduler/src/home.rs`); executor work remains typed (`services/executor/src/lib.rs`). Host HTTPS, QMP and Linux comparator IPC are not native inter-component transport.
2. **Linux shapes:** personality remains the POSIX translation boundary. Native services retain typed contracts (`services/native/src/lib.rs`). Kernel image composition still imports personality integration code, an existing layering exception, not evidence that the native API should acquire fds/ioctls.
3. **Daemons:** no new native socket-waiting daemon found. Native request polling remains an owner-called service (`kernel/src/browser_services.rs:225`), which also exposes ARCH-SMP-003.
4. **Renderer substitution:** retained Image/scene ownership remains separate from framebuffer submission (`browser_services.rs:253`, `acpi_host.rs:667`); no SMP interface requires apps to speak a GPU protocol. A GPU implementation and its conformance are not established by this audit.
5. **Board substitution:** AP/GIC/timer/exception instructions remain under arch/aarch64 and board. No claim that deleting qemu-q35 and adding z790 already works; device implementation coverage is outside this change. x86 deliberately remains one CPU.
6. **Copies:** native surface presentation retains shared immutable Image without a foreign-to-scene pixel copy, then CPU rendering writes a composed output and scanout transfers output to the framebuffer. The older fallback explicitly copies (`browser_services.rs:259–267`). Network/read copy counts are not independently instrumented by this audit; zero-copy claims for all such paths are unproven. No new serialized SMP handoff copy was found.
7. **Restart/panic:** full browser/component restart remains separate work; ARCH-SMP-001 blocks even the requested narrower production worker-panic guarantee. The owned fixture proves only its bounded operation.
8. **Unsafe growth:** unsafe_budget.toml additions cover architecture SMP/context/IRQ/mapping and integration bridges, with ADR0115–0117 rationale. arch-check passed; component service implementations inspected retain forbid(unsafe_code). Numeric lint success is not a proof of the contracts, and does not close the findings above.
9. **Expiries:** HACKS.md explicitly defers x86 SMP to M2 while the current milestone remains M1. The expiry is a real future gate, not inferred x86 acceptance. Existing bootstrap/panic exceptions remain relevant; no removal is justified by this audit.
10. **Test-only design:** AP/fault/wake/registry probes exercise production ownership protocols. worker_panic's monomorphic operation is specifically a fixture and is not a general production panic service. Treating it as such is ARCH-SMP-001.
11. **Familiar kernel mechanisms:** spin locks, per-CPU cooperative run queues, CPU-affine threads, IPIs and broadcast TLB maintenance are deliberate mechanisms recorded in ADR0115–0117, not native daemon/IPC drift. Migration and preemption remain excluded.
12. **Most urgent structural decision:** define production failure ownership and the actual service execution boundaries before adding more foreign workers. Otherwise future parallel work multiplies unowned panic state and owner-only service assumptions.

## I1–I12 design review of draft ADRs

I1, I2 and I8: examined handoffs preserve one address space, direct typed calls and owned tasks; no contrary transport found. I3: blocked by ARCH-SMP-001; whole-component restart is explicitly not established. I4/I6/I9: architecture-specific runtime stays in arch/board; this is not a new full hardware-portability or driver-conformance certification. I5: shared mapping retirement retains owned backing and typed page ownership; no new caller-made physical address release path identified. I7: retained scene ownership survives parallel raster; the intermediate capture concern remains unclassified. I10: no new native POSIX-shaped service API identified; existing integration exceptions remain. I11: lexical budget check passes, subject to the reviewed unsafe contracts and unresolved production failure boundary. I12: benchmarks were still running; no comparative performance or promotion decision is made by this review. The user permits a measured loss, but not a substituted claim of superiority.

Positive source findings: Homes exposes each Scheduler only to its authenticated home CPU; remote producers transfer Send tasks rather than borrowing another scheduler. WaitDomain holds its mutex across registration/wake/timeout arbitration; release-published epochs precede SGIs. Per-CPU IRQ tokens are CPU-tagged and LIFO. SharedMappings serializes journal/descriptor changes; break-before-make and broadcast TLBI completion precede retirement, with backing ownership retained and no table-page reclamation. Thread-record leases move owners out of the registry lock while retaining reservations; mapping destructors do not execute under that registry lock. These observations support the chosen design, not blanket acceptance of all interleavings.

## Evidence and documentation follow-up

Retained focused stages 1–4 provide useful red/green coverage, including cross-CPU wakes and TLB revocation. This reviewer did not rerun them while spark-3 was benchmarking. Stage 5 uses manually inspected captures; retain the distinction between that acceptance and the raw harness's unverified/host-signal result. No complete stage-5 failing-first guest evidence was established in this audit. Stage 6 and the 1-vCPU regression measurement were incomplete at review cutoff. No default artifact promotion is approved.

Reconcile append-only current-status statements after results: ROADMAP.md:60–63 and draft ADR headers still describe pending wiring/full-browser work that newer checkpoints supersede. Add an explicit multi-CPU cross-reference in ADR0108, rather than leaving its original retirement text apparently standalone. ADR0116:46 names VAE1IS whereas implementation `arch/aarch64/memory.rs:150` uses VAAE1IS; the latter's all-ASID scope is stronger, but exact documentation should match.

The Linux evidence uses stock multiprocess binaries with upstream WebDriver launch flags (including disabled site isolation), Qt/Xorg/virtio display, while native uses its own presentation stack. Preserve those differences, compiler settings, QEMU hash/model, RAM, host affinity and actual process/role evidence with the scores. Matching vCPU/RAM/pinning does not make every browser/display setting identical. Losing the comparison is a valid reported result; unresolved correctness and scope findings remain blockers regardless of scores.

## ARCH-SMP-002 independent recheck — first console fix

Reviewed the foreground retry loop in `kernel/src/browser_guest.rs:119–144`, controlled overlap hooks in `kernel/src/browser_smp_probe.rs:15–24` and `:69–86`, the real public mlibc `write` in `personality/libc/thread-runtime/src/smp_probe.rs:105–113`, and retained `tests/runtime-performance/smp/stage4-console.json`. No implementation edits or remote tests were performed by this reviewer.

The ordinary stdout fix addresses the reported interleaving: a failed CAS now retries without scheduling or acquiring another lock. In the inspected normal holders, serial formatting/writes do not call back into libc or acquire Host/scheduler locks. Optional/emergency diagnostics retain try-only acquisition. The controlled test publishes READY, acquires CPU0's console, publishes HELD, and releases only after the peer's actual output path publishes a failed-acquisition observation. The peer's DONE flag follows successful public write return. Acquire/release atomics establish the intended ordering; the existing joins retain all borrowed worker records. Its deliberate held-console wait is test-only and bounded by the external guest deadline, not a proposed production holder. The retained RED reports guest shutdown without PASS, and GREEN reports exact peer stdout plus console PASS, 64 executor retirements and completion of the four-worker fixture. These records support the narrow fix; raw remote logs were not independently re-read.

**Disposition: ARCH-SMP-002 remains open pending one repeated-pattern correction.** `browser_guest.rs:163` still treats `with_console` contention in `stage` as fatal. `stage("pump")` executes after `aluminos_browser_entry_v1_start` (`browser_guest.rs:459–463`), when browser workers may already emit stdout. CPU0 progress logging can therefore race peer output and terminate the guest through the same busy-console policy. Make stage output mandatory with the same serialization contract or explicitly best-effort; do not leave ordinary diagnostic contention fatal. No new unsafe ownership defect or test-hook deadlock was identified in the inspected retry/handshake path. ARCH-SMP-001 and ARCH-SMP-003 are unchanged and remain blocking.

## ARCH-SMP-002 final source recheck — resolved

**Disposition: ARCH-SMP-002 is closed for the reviewed contention defect. ARCH-SMP-001 and ARCH-SMP-003 remain blocking.** The final implementation factors `foreground_console` (`kernel/src/browser_guest.rs:119–130`) and uses it both for mandatory stdout (`:132–141`) and every `stage` message (`:163–165`). Unsuccessful acquisition does not invoke the closure; successful acquisition invokes it once and releases with Release ordering. The remaining `with_console` call sites were inspected: they are optional diagnostics, terminal reporting, or focused-test completion, and no remaining caller turns ordinary acquisition contention into guest failure. The helper explicitly rejects missing services before retrying. The reviewed production callers do not acquire Host/personality/scheduler locks or schedule while owning the console, so holding the personality state lock while waiting does not introduce an identified reverse lock dependency.

The focused helper uses this same acquisition path and consumes its FnOnce only after successful acquisition (`browser_guest.rs:143–146`). The contention hook now accepts only a non-CPU0 attempt after HELD (`kernel/src/browser_smp_probe.rs:24–26`), preventing CPU0's preliminary acquisition retry from satisfying its own handshake. The public mlibc write still must return its full count before DONE, followed by executor and pthread completion. No added unsafe construct or fixture ownership defect was found.

Evidence limit: the implementation author reports final focused run `run.k2ULjbrT` passing the complete console/pthread/executor gate and is retaining its compact record in `stage4-console.json`. At this source recheck's first read, the compact file still contained earlier RED `run.HUtDnHx8` and GREEN `run.IsPOfoVq` evidence; the final run was not independently executed or its raw logs read by this auditor. Closure is based on the source correction plus the existing controlled red/green proof of the acquisition behavior, with the final rerun attribution explicit.

Documentation precision: the production holder contract is bounded serial formatting/output, but focused-test completion calls `Running::finish` under the console after `stop_joined`; that routine also waits for AP stop using atomics and a hardware deadline (`arch/aarch64/smp.rs:548–570`). This is a test completion exception to “only serial writes,” not a production console lock cycle found by this review. Arbitrary panic while holding the console remains part of the separate unresolved production failure contract, not reopened as this ordinary-contention defect.

Final compact evidence subsequently inspected: `stage4-console.json` now contains `run.k2ULjbrT`, `result=Ok(Pass)`, exact peer stdout and console-progress markers, 64 owner executor tasks/retirements/remote notifications, all four worker identities/homes, and full fixture PASS. The retained serial SHA-256 is `ba8a50f9d17dc9c71b3ca269edfb1fcec8f2b60410009aaa29e0eeb4bbb56625`; source-manifest SHA-256 is `24f0f7702b8dd844fa11c9476f74d5c7602b5ba97852f5e82335c119fb954dae`. These are recorded hashes, not independently recomputed remote hashes. This closes the compact-evidence timing qualification above. ARCH-SMP-002 remains resolved; no wider acceptance is implied.

## 2026-10-29 codec plugin prerequisite — independent agent source review

The independent smp_audit agent reviewed Plugin/Endpoint and the frozen Promise
and Thread implementation. No ownership blocker was found for the focused
owner hook-queue path: worker captures only WorkerState, owner retains Promise
callbacks, delivery stays reserved through destruction, and final join precedes
Endpoint destruction. The agent found a production completion race: the last
worker notify precedes ThreadState::Exited, while retire required has_exited.
The implementation now joins after acquiring action completion and draining
owner work; it no longer depends on another wake, and is not described as wholly
nonblocking. This correction still needs guest regression/evidence review.

This source review does not accept nested dispatch/destructor reentry or
Queued/Working cancellation: the current Probe only nests poll with all results
already delivered, retains Promise references, and closes ready captures.
Production install, native executor reservation and wake are not implemented.

Independent final recheck confirmed corrected GREEN run-1793266098118449585-1348797
and matching current source. All12raw hashes, three codec manifests, exact result
and markers match stage4-codec-plugin.json. No blocker remains for this narrow
hook-queue prerequisite; the excluded production/lifecycle cases remain open.

## 2026-10-29 HTTP terminal publication independent recheck

smp_audit confirmed Release-before-notify in all three HTTP terminal exits,
Acquire consumption, and Worker destruction before publishing failure/normal
completion. Eight raw hashes and exact RED/GREEN results/markers match
stage4-http-terminal-publication.json; current worker/probe match GREEN source.
No blocker for this checkpoint. Dynamic evidence covers owned failure and the
actual final-notify boundary only; other exits are source-reviewed, not separately
guest-qualified. No statistical lost-wake claim follows.

## 2026-10-29 codec native executor prerequisite

Independent smp_audit source review accepted owner-only active_plugin, polling
outside Rust state/IRQ borrows, exclusive owner capture adoption and combined
HTTP160+codec8reservation. Fixture detach with a live idle worker is safe because
the worker never reads registration; production lifecycle remains stricter.
Final independent evidence review verified all8raw hashes, both codec manifests,
exact results/markers and matching bridge/probe source in stage4-codec-executor.json.
GREEN has32remote notifications,30wait entries,3WFI/3SGI observations. No blocker
for this narrow prerequisite. Deterministic wake interleavings, nested reentry,
queued/working cancellation, combined quota saturation, formats and production
installation remain open.

## 2026-10-29 codec reentry independent checkpoint

smp_audit verified eight raw hashes, both manifests, eight object hashes and
compiled Plugin/Probe source hashes against stage4-codec-reentry.json. Recorded
RED-to-GREEN diffs match exactly; current sources match GREEN. Negative ACK-before-
clear produces the targeted ninth-admission assertion and then timeout, not a
normal guest FAIL; no released-early marker is claimed. GREEN has explicit held
reservation and nested resolution/destructor dispatch markers with full PASS.
Verifier requires the new markers for selected codec inputs. No blocker for
this narrow reentry checkpoint; other recorded integration limits remain open.

## 2026-10-29 codec queued/working close checkpoint

Independent smp_audit verified eight raw hashes, both manifests, eight object
hashes and compiled-source hashes for stage4-codec-cancel.json. Current sources
match GREEN; only queued cancellation check differs, Probe identical. RED is
explicit TESTFAIL without timeout,8decoder calls/0skips/1callback/joined. GREEN
is2calls/6skips/1callback/joined/fullPASS. No blocker for this narrow checkpoint.
Working gate is before Gfx; final shutdown uses detached owner hook queue.
Production executor shutdown and other recorded integration limits remain open.

## 2026-10-29 codec frozen formats checkpoint

smp_audit independently verified embedded fixture bytes and upstream pixel/
alpha/animation expectations. Final review verified eight raw hashes, both
manifests, eight object hashes, compiled-source hashes and exact results in
stage4-codec-formats.json. Only is_animated transfer differs; Probe/Fixtures.h
identical. RED JPEG/WebPpass/GIFfail/TESTFAIL; GREEN allthree/fullPASS. No blocker
for these payloads/properties; broader format conformance and remaining public
install/production lifecycle/wake/quota qualification stay open.

## 2026-10-29 authoritative OS-only scope correction

User clarified that serial work chosen by Ladybird is acceptable; only OS
limitations should be removed. The codec replacement, installer wrapper, foreign
ABI/poll hooks, selected objects and prototype-specific placement override were
removed from active sources. Every codec evidence status is WITHDRAWN, with its
historical status retained; ADR0119 is withdrawn. No ordinary browser image
enabled the prototype. Historical remote snapshots are retained for traceability.

Independent smp_audit confirmed removal of active codec replacement and found
no other active --wrap/__wrap_ paths. It classified native HTTP as migration of
the already-existing Rust OS Manager behind the unchanged frozen RequestClient
ABI, with owner-only callbacks; this removes OS service/device ownership limits,
not browser algorithms. Do not describe that task as an existing Ladybird
pthread. No tracked Ladybird bridge/source, C++ input tooling, mlibc pin or official
Speedometer changes were found. This audit did not rehash all remote archives.

### 2026-10-29 shared-home source follow-up (/root/smp_audit)

Independent auditor found no blocking source findings in shared-home profiles:
matching v5/1CPU/8GiB boot contract, HTTPS fixture lifecycle, four authentic
pthread homes/TLS/identities and exact executor retirement, HTTP join0, preserved
four-CPU console/SGI/panic gates. No frozen browser algorithm replacement.
This source review does not independently accept guest results or close the
six-stage objective. Focused runtime evidence is stage4-browser-shared.json.
