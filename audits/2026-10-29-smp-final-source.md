# SMP final source/architecture review — 2026-10-29

Independent reviewer: `/root/smp_audit`; implementation was written by another agent.

**Disposition: no new blocking implementation defect found in the reviewed paths. This is a bounded source review, not final SMP/runtime/performance acceptance.** ADR acceptance remains conditional on the documentation/cost issues below and the separately tracked runtime completion gaps. No browser, build, test, archive hashing or remote workload was run for this review. Only this audit file was written.

The user's correction governs this review: preserve frozen Ladybird execution; owner-local application work is legitimate. ADR0119 and all codec replacement evidence are withdrawn and excluded. Native HTTP relocates the pre-existing Rust OS Manager behind the unchanged request ABI; it does not replace a frozen browser algorithm. There is no requirement here to introduce decoder threads.

## Review population and limitations

Read current GOAL §6, ARCHITECTURE, HACKS, ROADMAP, the previous audit and ADR0115–0118/current supplements; earlier independent reviews covered ADR0019/0034/0073/0096/0097/0108/0113 and their ownership contracts. This review revisited the late shared-mapping, topology, primary-stack, service and panic changes against those contracts.

Reproducible random sample: sorted union of tracked changed and untracked Rust files; exclude `tests/`, `/tests/`, `xtask/`; keep source sizes strictly between 3,000 and 13,000 bytes; `random.Random(20261029).sample(population, 10)`. All ten selected files were read:

1. `kernel/src/smp_host_scheduler.rs`
2. `kernel/src/net_device.rs`
3. `arch/x86_64/paging.rs`
4. `kernel/src/smp_runtime_probe.rs`
5. `kernel/src/browser_smp_probe.rs`
6. `kernel/src/owner_ledger_smoke.rs`
7. `kernel/scheduler/src/wait.rs`
8. `arch/aarch64/smp_surfaces.rs`
9. `kernel/src/thread_smoke.rs`
10. `personality/libc/thread-runtime/src/lib.rs`

Additional complete or targeted control-flow/ownership reads: `arch/aarch64/{shared_mapping,host_mapping,irq_local,memory,mapping_owner,transition,smp,smp_retirement}.rs`; `kernel/scheduler/src/{lib,home}.rs`; `kernel/memory/src/frames.rs`; `kernel/src/{irq_tokens,smp_runtime,thread_affinity,thread_records,personality_threads,acpi_host,virtio_device,heap,native_surfaces,native_operation,native_http,browser_http,browser_owner,browser_services,browser_guest,component_runtime}.rs`; `services/executor/src/lib.rs`; `services/http/src/{worker,engine,client}.rs`; `ui/scene/src/surface.rs`; `unsafe_budget.toml`; `arch/layers.toml`. Several of these large files were inspected by relevant ranges, not claimed as exhaustive line-by-line reads of unrelated paths.

Per-file edit-frequency history is unavailable for the accumulated uncommitted diff. The additional high-risk reads do not certify the literal “every file touched more than five times” history requirement. `git remote -v` is empty; issues below are local issues tagged **arch**, not externally filed tickets.

## Current issues

### ARCH-FINAL-001 — Canonical topology and ADR status text is stale

**Nonblocking implementation; blocks clean final ADR/document acceptance. Tag: arch.**

`ARCHITECTURE.md:8` describes existing pthreads as CPU1/2/3 and native HTTP as CPU2 without qualifying that statement as a four-CPU composition example. The implementation selects actual-count homes (`kernel/src/thread_affinity.rs:8`, `kernel/src/browser_guest.rs:396`) and now supports owner/HTTP/pthreads sharing home0. `ROADMAP.md:8` describes that newer policy correctly. `adr/0117-native-thread-affinity.md:3` still says no browser SMP score exists, and `adr/0115-arm-smp-scheduler.md:3` still lists production personality/independent review as wholly pending despite later qualified sections.

Required disposition: replace contradictory leading summaries with one authoritative current contract and separately dated evidence. Keep fixed IDs only as explicit fixture/composition examples. This is not a request to change working scheduling policy or rerun benchmarks.

### ARCH-FINAL-002 — Presentation shares the global mapping lock; its cost is not closed

**Nonblocking memory-safety finding; outstanding acceptance measurement. Tag: arch.**

`arch/aarch64/shared_mapping.rs:104` executes full `present_display` through the same transaction/lock used by map/protect/unmap (`:107`). Consequently synchronous framebuffer presentation holds local DAIF masked and excludes peer mapping transactions for its duration. This is conservative and ownership-correct, but it is a real cross-service serialization point, not merely a metadata lock. ADR0116's contention discussion still calls for this cost to be measured; prior mapping/heap stress intervals do not isolate production presentation contention.

Required disposition: record observed hold/wait cost for this actual path (or explicitly retain it as an unmeasured acceptance limitation), alongside existing transaction measurements. No allocator/renderer rewrite is prescribed. Do not infer from this source observation that it caused a particular Speedometer result.

### ARCH-FINAL-003 — Generic fatal panic is fail-stop, not isolated worker termination

**Explicit limitation; not a new blocker for the accepted owned-native-HTTP scope. Tag: arch.**

`kernel/src/native_operation.rs:35` admits only privately reviewed owned `Send + 'static` Rust operations with authentic current stack and zero Host-mask depth. `:61` routes a panic to that CPU's boundary, refusing recursive/masked/wrong-stack recovery. `kernel/src/component_runtime.rs:39` otherwise sets global PANICKING; `:55` ultimately halts when no bootstrap fatal context exists. Other CPUs are not promised useful continued service after this generic path.

The production HTTP operation is a genuine narrower boundary: `kernel/src/native_http.rs:92` moves the whole Engine/FixedNet owner into it, and `:169` destroys owned state before supervisor failure. `kernel/src/browser_http.rs:84,92,100` publishes finished before final notification and returns explicit exit0/42. Existing native HTTP panic evidence therefore addresses the original finding for that path. It does not establish arbitrary C++/masked panic isolation, device reset, component restart or recovery from a hardware fault. Keep this distinction in the final contract; do not silently generalize the focused result or add unsafe foreign unwinding.

## SharedMappings Boundary and TLB disposition

`SharedMappings::new` consumes the exclusive permanent Active owner (`arch/aarch64/shared_mapping.rs:27`). Local admission authenticates actual controls and the registered CPU-local IRQ vector (`:40`), producing a non-Send/non-Sync local context. The transaction masks locally before taking its Acquire lock and releases it with Release; no mutable Active reference escapes (`:107–138`). Poison on an ordinary transaction error is sticky. Recovery from an arbitrary panic inside table mutation is not offered.

`Boundary::enter` (`:142`) captures actual DAIF, masks all exceptions, checks current MPIDR and local controls, installs the original retained fatal vector, then verifies controls. That fatal vector is **not CPU0's mutable IRQ runtime**: `arch/aarch64/transition.rs` defines sixteen independent stackless mask-and-loop slots. It touches no shared scratch stack, TLS, Host or allocator. Drop (`shared_mapping.rs:161`) verifies fatal controls, restores this CPU's captured IRQ vector, verifies it, and finally restores exact saved DAIF. It does not reuse a CPU0 IRQ token or overwrite TPIDR_EL1. Raw masking here is private execution-boundary control; it is not the shared-state exclusion argument.

`arch/aarch64/memory.rs:139–157` performs table-write ordering, all-ASID/all-level inner-shareable `vaae1is` for small ranges or `vmalle1is` otherwise, followed by DSB ISH/ISB. The shared lock excludes software publication/retirement overlap; stable admitted shared roots and coherent Inner Shareable tables are essential constructor/boot preconditions. The standalone bootstrap `vmalle1` in `arch/aarch64/mod.rs:128` is before SMP admission, not the concurrent publication path.

Owned protection/removal preserves the journal/BBM path (`arch/aarch64/mapping_owner.rs:178–217`). The owner is marked unhealthy before mutation; whole reservation vacancy is checked before VA release, and backing is returned only after completed invalidation. Caller ownership and personality pins must exclude legitimate remaining accesses; TLBI cannot revoke a live Rust borrow by itself. The finite retirement supplement retains pages until every CPU ACK after its probe (`arch/aarch64/smp_retirement.rs:26–85`); timeout retains ownership. This supports its stated quiescent one-address scope, not arbitrary concurrent access-after-free.

No new Boundary/TLBI aliasing or cross-CPU completion defect was found under these preconditions. Actual hardware qualification remains the separate retained guest evidence.

## Ownership, topology and unsafe disposition

* `kernel/scheduler/src/home.rs:17–69` publishes permanent home schedulers with Release/Acquire and authenticates current CPU before dereference. Remote submission carries `TaskTransfer`, not a peer scheduler/Core reference. `kernel/scheduler/src/lib.rs:178–209` separates owned Send tasks from local tasks; its foreign constructor remains unsafe and requires the authentic pthread lifetime/sharing contract. `personality_threads.rs:122–153` publishes registries before queue admission and cleans up unstarted rejected packages. Numeric entry/argument fields alone are not treated as Send proof.
* `arch/aarch64/smp.rs:290–355` reconciles admitted topology and allocates real per-CPU stacks before release publication. The ceiling64 is a representation/resource limit, not actual topology; RSS/Aff0 limitations are explicitly rejected (`:280`). `smp_runtime.rs:68–110` uses discovered count; hooks supply caller policy. CPU0 bootstrap/device ownership is a deliberate resource owner, not a claim that all tasks run there. The primary dispatcher changes stacks before first real dispatch (`smp_runtime.rs:113`, scheduler `:426`). Focused four-element test arrays are not production topology defects.
* `arch/aarch64/irq_local.rs:49–85` masks before taking its token-stack lock; `kernel/src/irq_tokens.rs:19–39` uses CPU-tagged non-reused generations and LIFO validation. Wrong CPU/stale/order rejection cannot restore guessed flags. Restore drops the guard before unmasking. IRQ handlers must continue to avoid these services, allocation and scheduling.
* Frame accounting (`kernel/memory/src/frames.rs:292`), bootstrap heap (`kernel/src/heap.rs:176`), records (`kernel/src/thread_records.rs:7`) and Surface registry (`kernel/src/native_surfaces.rs:89`) use explicit exclusion. Surface pixel safety additionally depends on writer identity and retained Image ownership; `ui/scene/src/surface.rs:59–75` refuses reacquisition while readers survive. Metadata locking alone would not suffice.
* `acpi_host.rs:534–547,767` restricts mutable legacy State to admitted bootstrap foreground; shared heap/counter/mapping paths do not expose it. Runtime NIC handoff revokes legacy claim access before selected-home Release publication (`:1136–1152`). `net_device.rs:64–75` grants Send only to the private initialized FixedNet; operations check home, quarantine is sticky, and Backend/DMA backing remains retained. `virtio_device.rs:198,213,237,255,282` rejects affine setup after transfer and routes runtime BAR access through the lease. Retention is not reset/quiescence or reclaim proof.
* Native HTTP completion moves typed owned buffers. Supervisor reservations include worker-live and owner-held deliveries (`services/http/src/worker.rs:175–235`). `browser_http.rs:153–161` destroys descriptors/capture before final lease ACK, without foreign reentry afterward. `services/executor/src/lib.rs:127,191–200,235` retains native capacity through destruction and snapshots epoch before poll. No Promise-bearing foreign capture migrates to the native HTTP worker.

Unsafe growth is accounted by per-file entries in `unsafe_budget.toml` (including shared_mapping14, net_device1, browser_owner21, personality_threads26, smp_runtime6); ADR0115/0116/0117/0118 document the trusted boundaries. The reviewed Send/Sync and raw-access sites have specific ownership arguments rather than local-IRQ-only SMP claims. Safe component implementations retain their forbid policy; trusted scheduler/personality/architecture boundaries are the existing budgeted exceptions. No codec unsafe/link wrapper remains. This review did **not** rerun lexical budget/source policy; the final tree must retain the author's corresponding remote check artifact. Budget compliance by itself is not a soundness proof.

## GOAL §6 checklist

1. **I1/I2 native transfer:** one address space, owned TaskTransfer/HTTP Work/Data/Delivery, no added serialization pipe or protocol transport (`home.rs:67`, `worker.rs:205`). Existing foreign ABI structs are personality boundaries, not inter-component IPC.
2. **I10 Linux shapes:** fd/errno/pthread raw translations remain in personality; the sampled thread-runtime trait explicitly scopes its ABI (`personality/libc/thread-runtime/src/lib.rs:39`). Kernel composition wires that adapter, while native scheduler/HTTP interfaces remain typed. No new fork/ioctl/proc-style native contract found.
3. **I8 daemon:** none found. Native HTTP task owns a network client and direct typed service state; it is not a socket server for native clients (`browser_http.rs:80`). QEMU fixture servers are host tests, not OS services.
4. **Renderer substitution:** scene Images and Surface leases remain independent of scanout (`native_surfaces.rs:71`, `shared_mapping.rs:104`). No new app-visible GPU protocol. GPU implementation is not claimed.
5. **Board substitution:** MP/GIC/TLBI/vector instructions remain in arch/board; x86's sampled encoder is pure and remains preserved. A new board still needs its real admission/resources; portability to an unimplemented board is not accepted by this source review.
6. **Copies:** scheduler transfer moves owners; HTTP Body stays owned through delivery and is borrowed by callback (`browser_http.rs:147–150`). Foreign request conversion, TCP/TLS buffers and framebuffer composition/copy remain real costs; no universal zero-copy claim. No new serialized copy layer found.
7. **Restart/panic:** native HTTP has isolated owned failure accounting; arbitrary foreign/device/masked failure and full component restart remain outside the promise (ARCH-FINAL-003). DMA backing is retained on failure. The old bootstrap filesystem restart smoke is not a browser restart proof.
8. **Unsafe:** see bounded review above; additions require budgets and ADR. No blanket Send of BrowserOwner/foreign Promise/Driver was introduced. Future operations admitted to run_owned need review of reachable calls and shared captures even if the type is Send.
9. **Hacks:** X86-SMP-DEFERRED is explicit (`HACKS.md:25–31`), expires M2; no x86 SMP acceptance. Its prose says implement before leaving M1, consistent with M2 expiry. Permanent failed-NIC retention and no restart are documented design limitations, not reclamation claims.
10. **Test-only code:** smp_host_scheduler, smp_runtime_probe, browser_smp_probe, smp_surfaces and owner_ledger_smoke are focused qualification fixtures. Their literal four-CPU/ring/iteration values must not become service policy. Withdrawn codec creates no remaining implementation obligation.
11. **Linux resemblance:** pthread/futex translation and per-CPU run queues are conscious compatibility/scheduling mechanisms (ADR0073/0115/0117). Typed direct services and no process/IPC boundary preserve I2/I8; similarity of synchronization primitives is not architectural drift by itself.
12. **Structural priority:** preserve authentic home/ownership capabilities instead of spreading numeric CPU checks or sharing affine Host/driver/scheduler references. Homes, selected RuntimeHome and private FixedNet establish that separation now. General panic/restart would require another ownership/quiescence protocol, not broadening the current catch boundary.

## ADR and prior-issue dispositions

* **ADR0115:** source design reviewed; topology-aware fixed-home schedulers/primary stack acceptable within stated resource limits. Update stale status, retain x86 exception; runtime completion remains separate.
* **ADR0116 / ADR0108 supplement:** source BBM, broadcast completion and lifetime protocol reviewed with no new blocker; ARCH-FINAL-002 and final evidence reconciliation remain before unconditional acceptance.
* **ADR0117 / ADR0073 / ADR0096 supplements:** owner-only web semantics and immutable affinity reviewed; correct canonical topology/status prose (ARCH-FINAL-001). No demand to move frozen owner-local image work.
* **ADR0118:** owned native HTTP/device boundary reviewed; accept only its explicit failure scope, not generic worker recovery. Native service relocation remains within corrected OS-only scope.
* **ADR0119:** withdrawn; neither accepted nor pending implementation.
* Previous **ARCH-SMP-001:** native HTTP production portion addressed; generic limitation now ARCH-FINAL-003. **ARCH-SMP-002:** remains closed. **ARCH-SMP-003:** native HTTP placement addressed; decoder requirement superseded by explicit user correction. It must not remain a blocker demanding browser replacement.

A later final runtime/measurement acceptance must reference the accepted source snapshot, completed applicable 1CPU regressions, retained million-wake/latency relevance, current browser results and matched comparison configuration. This source report does not promote an artifact or assert completion of the six-stage goal.

## Final evidence disposition — 2026-10-29, before native4 completion

This supplement reviews the new `tests/runtime-performance/smp/ACCEPTANCE.md`, `final-onecpu-inventory.json`, `final-million.json`, `final-source-policy.json`, `final-linux-comparison-provenance.json`, final Google acceptance record, and corrected leading sections of ARCHITECTURE, ROADMAP and ADR0115–0118. It does not repeat the source audit or claim a fresh independent rehash of remote raw files. No tests, builds or browser runs were performed; the active native4 run was neither polled nor awaited.

* **ARCH-FINAL-001 closed:** current leading summaries distinguish discovered topology/caller placement from four-CPU fixture choices, acknowledge completed native HTTP failure evidence, withdraw the codec replacement and keep final performance acceptance pending. ADR0115–0118 now have an appropriate independently source-reviewed, runtime-conditional disposition.
* **Applicable one-CPU regression gap closed:** the final inventory records all12 default ARM cases with their expected verdicts plus explicit browser, mapping, memory and owner-ledger runs. The three excluded cases have explicit x86-only harness guards. The default browser regression uses its actual default profile; the mismatched-candidate failed attempt remains disclosed. Shared-runtime native1 has separately reviewed cold-navigation evidence at31.48, without reload.
* **Current wait/wake and policy gaps closed:** final-million records1,000,000 receipts, zero lost wakes and mean2876.571264ns (min336/max720864), supplementing prior negative controls and remote-idle evidence after late runtime changes. This is unpinned publication-to-receipt latency, not isolated IPI cost. The current benchmark source snapshot has a successful retained source/unsafe-budget policy check; the independent soundness assessment remains the source review above.
* **Final Google gate accepted within its manual scope:** I inspected all four retained PNGs: consent, post-consent home, search results with decoded images and a coherently scrolled result view. The record binds these to4CPU/8GiB, actual pre-CONT host affinity5/6/7/8 with helpers9, unchanged candidate and32 physical-input arrays. Consent-button action provenance is in the retained input records, not inferred solely from the static home image. Diagnostic harness “unverified” and manual termination are disclosed; this is rendered-interaction acceptance, not an automated harness PASS.
* **Linux comparison provenance gap closed:** the new consolidation records actual Ladybird/RequestServer/ImageDecoder/WebContent processes and matches retained Linux4's QEMU binary, machine/CPU model,8GiB and affinity to the final native4 configuration. The retained result is30.20. Same upstream revision does not mean identical platform build: portable patches, compiler/frontend/display and WebDriver flags remain disclosed. No new Linux run or Linux profile is required by this disposition.

**Explicit retained limitations:** ARCH-FINAL-002 is dispositioned as unmeasured presentation-specific lock hold/wait cost, as previously permitted; it is not a newly required implementation or measurement gate. Shared-service exclusion and focused measurements are retained. ARCH-FINAL-003 remains the documented foreign/masked fail-stop limitation, while native owned HTTP panic/terminal/join42 evidence satisfies its narrower production contract. No foreign-frame unwind or full restart is accepted. Codec replacement/ADR0119 remains withdrawn under the user's scope correction; owner-local image decoding creates no remaining obligation. x86 stays single-CPU with its recorded expiry. Single benchmark observations and diagnostic native-only profiling do not establish statistical significance or exact scored-interval attribution; known frozen-workload JavaScript errors must remain disclosed.

**Only remaining concrete gate:** finish and assess the already running final native4 measurement, retain its result/capture/configuration and usable diagnostic profile with honest coverage limits, complete its post-run immutable-input rehash/source provenance, and reconcile the three scores with native1=31.48 and Linux4=30.20 in final acceptance/comparison/ADR status text. Existing inventory subrecords saying “in progress” are historical; the final consolidation must identify the completed authoritative record. Report a loss or lack of speedup plainly and explain what the profile actually supports. Do not promote an artifact unless native4 exceeds both comparison scores. No additional mandatory implementation prerequisite or fresh runtime campaign is identified by this limited disposition. The six-stage goal remains pending that final gate, not already accepted.
