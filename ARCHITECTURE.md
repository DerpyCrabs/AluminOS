> Historical SMP scope correction (2026-10-29): the experimental ImageCodec replacement
> is withdrawn. Preserve frozen Ladybird execution semantics; qualify the OS's
> ability to run existing pthreads, not newly introduced browser parallelism.
> ADR0119 and codec-* evidence below are historical, not active acceptance gates.

# AluminOS architecture

The active November work is defined in [GOAL.md](GOAL.md): current Ladybird,
A2000 presentation and hardware video decoding. Builds and executable tests run
on Mind/Spark. The ARM acceptance narrative below describes the October baseline;
its frozen-browser and OS-only scope restrictions do not constrain the new goal.
See [the current migration](toolchains/cxx/current/README.md) for the replacement
engine's verified boundaries and remaining integration work.

## Historical ARM SMP acceptance

ARM SMP acceptance is complete within the user-corrected OS-only scope; see
[the acceptance record](tests/runtime-performance/smp/ACCEPTANCE.md). The browser composition pins the engine
owner to CPU0. Existing pthreads receive fixed homes from a round-robin policy
over the discovered non-owner CPUs, sharing CPU0 when it is the only CPU. The
initialized NIC and native HTTP/TLS/request Manager belong to one fixed native
task selected by the same topology policy (CPU2 in the four-CPU profile, CPU0
in the one-CPU profile). These are composition choices, not kernel role labels
or a four-CPU limit. Requests
and replies move as owned typed values; no serialized IPC or daemon was added.
Web callbacks and all task/microtask ordering remain on the engine owner.
Frozen Ladybird/dependency archives, mlibc and the official benchmark stay unchanged.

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

That SMP tranche used ARM virt/KVM on spark-3; its x86 baseline was single-CPU.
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

Final measurements and evidence reconciliation are complete in the acceptance record.
Frozen owner-local decoder execution is allowed by the user correction; ADR0119
is withdrawn. Production native HTTP failure isolation and its focused and actual
Google gates are recorded above. x86 remains single-CPU. No default artifact
promotion. Compact evidence: tests/runtime-performance/smp/.


AluminOS is a shared-address-space native OS. On ARM, genuine Ladybird C++
archives, the Rust OS, desktop, compositor and native services are linked into
one kernel image and execute at EL1. The browser is not a Linux process behind
an emulated syscall boundary. Its libc personality and C ABI adapters translate
library APIs into direct native calls. They remain useful compatibility code;
removing a function call would not remove an additional process boundary.

Current GPU verification uses x86 on Mind with A2000; Spark 2 cross-builds the
current engine and runs focused x86 guest checks. ARM acceptance records retain
their original scope. The historical bootstrap records below are not the current
browser feature inventory.

## Native subsystem boundaries

| Responsibility | Native contract and current implementation |
| --- | --- |
| Execution | `services/executor` owns callback/timer ordering, cancellation, wake/park and owner-thread retirement. The browser personality only exports the C adapter. The kernel uses the native runtime directly. LibWeb task/microtask/render ordering remains in the browser. |
| Threads | The OS cooperative scheduler owns stacks, TLS and CPU context. The browser engine owner and existing raster pthread share the address space. Native network/TLS/request work runs onCPU2 through the ADR0118 owned task; decoder promises remain owner-local. A worker boundary is not a process boundary; callbacks transfer owned captures without serialized messages. |
| Rendering | `ui/scene::SurfacePool` owns native CPU allocations. Exclusive write leases become immutable retained Images. The ARM raster worker paints directly into that allocation, then the desktop retains the same pixels by identity. BGRA is explicit. The virtio-gpu display attaches the packed browser Image’s own pages and transfers and flushes damage after fenced reader retirement; eligible full-output browser frames skip CPU composition. Chrome writes into the same allocation. Ramfb and incompatible-layout fallbacks count their copies. |
| Presentation retirement | One outstanding browser presentation orders reuse of its two stores. The desktop replaces its prior reader before acknowledging the frame. Retained readers prevent a new writer. Resize may keep old and new generations alive together. |
| Bulk memory | `services/native` already exposes owned page and mapping leases, aligned page allocation, protection and release. Genuine C++ anonymous/aligned allocations use those native mechanisms through the personality adapter. The native UI heap is separately backed by authenticated owned frame leases. No fd or simulated process map is needed. |
| Networking | Native DNS/routing, TCP, TLS and HTTP drive real traffic. Request callbacks cross a direct asynchronous ownership boundary and return to the engine owner. Certificate/name/time validation is part of that service. |
| UI and input | Native desktop, retained scene, system chrome and input routing run in the OS domain. NativeView is an in-process PageClient with direct callbacks. |
| Files/resources | Typed owned file/directory interfaces hide storage implementation. Current RAM-backed resources do not require future ext4 consumers to know RAM filesystem internals. |

A single address space does not mean one undifferentiated callback queue or one
thread. Web task ordering, microtasks, nested pumps, worker ownership and frame
retirement are observable contracts. They remain explicit even when no IPC,
system-call trap or process address-space switch is involved. Structured cloning
required by web APIs likewise remains a web semantic operation.

## Architectural changes in this tranche

ADR0096 extracts the reusable native executor without changing dispatch policy.
ADR0097 defines the native surface lease and retirement protocol. Fresh ARM
guests verified Google form search/scrolling and completed Speedometer2.0
(6.458runs/minute, with the retained compatibility caveats). Genuine ARM
derivative14 replaces three archive members to use that protocol. The legacy
snapshot presentation ABI remains for the preserved x86 archive closure.

The surface producer receives a fresh writable view for each paint. Temporary
Gfx/Skia wrappers are destroyed before publication; persistent backing-store
wrappers retain only identity/lifetime and cannot access pixels outside a write
lease. The safe scene enforces retained-reader exclusion. The composition root
handles the narrow trusted C++ pointer boundary under the existing cooperative
context and allocator rules. This contract is CPU-only; asynchronous GPU and
SMP publication require their own implementation and evidence.

New Google/Speedometer configurations use 1 vCPU and 8GiB RAM, as requested.
The native UI heap receives a 128MiB owned growth region because surface resize
must overlap live old/new allocations. The table arena is configured for the
verifier's existing covered-memory bound at that RAM size. These are resource
provisioning changes, not allocator or page-table algorithm optimizations.

## Remaining subsystem work and external applications

The architecture provides direct calls, owned shared resources and native
execution for the current browser/UI experiment. Native applications are built
into the OS image; there will be no general native application loader. Complete
component lifecycle/restart support, SMP and an in-OS Linux VM application bridge
remain future work.

The intended compatibility boundary is an explicit Linux VM for Linux apps.
Cross-VM input, display, files and network exchanges will need an owned service
interface; their IPC cost belongs at that boundary. The current ARM Linux VM is
a comparison machine on Spark3, not an application VM hosted inside AluminOS.

This tranche does not tune GC, allocation algorithms, layout, raster loops,
network heuristics or the benchmark. Subsequent performance work must measure
those actual subsystem implementations. Historical scores with different RAM,
archive and instrumentation configurations are not causal evidence for a
particular architecture change.

## Bootstrap acceptance baseline (2026-10-26)

The following baseline describes the earlier accepted bootstrap tranche; later
features have their own tests and acceptance records. ROADMAP.md now records only
the active unfinished outcomes, not the accumulated historical milestone list.

The present code contains Limine entry paths for aarch64 and x86_64, a no_std Rust
bootstrap, pinned uACPI barebones table discovery behind Rust/C FFI, firmware-table
parsing, serial register traits with PL011/16550 implementations, board selection
and board-specific test exits. See kernel/src/main.rs, firmware/acpi/INTERFACE.md,
drivers/serial/SPEC.md, arch/aarch64, arch/x86_64 and board/.
Owned 4KiB active tables, retained ACPI storage, a bounded heap and a native RAM
filesystem are verified by the sixteen-image guest matrix. Evidence is recorded
in `audits/2026-10-26-filesystem-memory-matrix.md`.

The trusted boot runtime catches real Rust panics around an owned filesystem
graph, drops it, verifies heap reclamation and restarts fresh state on both targets.
Native components are integrated into the OS image; a general application loader
is out of scope. There is no per-component heap or concurrent supervisor. There
are no interrupt, timer or SMP interfaces yet. The existing serial trait is not
a completed device-class architecture. General frame allocation, scheduling, DMA,
At that historical baseline, persistent storage, network, interactive window policy, personality and Ladybird were pending. See the current inventory above and ROADMAP.md.
A safe retained scene/CPU renderer presents actual framebuffer panels on both targets;
the twenty-image matrix and matching QMP captures are accepted in
`audits/2026-10-26-display-final.md`. Input and text are not implemented.
No benchmarks or performance claims exist at this stage.

Native components must share one address space and privilege level, use typed
ownership-based function calls, and avoid serialized native IPC. POSIX belongs
only in the personality for foreign applications. C uACPI is an explicit firmware
library boundary; it is not permission to implement native system services in C.

Architecture-specific runtime code is confined to arch/aarch64, arch/x86_64 and
board/. Host tooling may select targets; cfg(test) is allowed. Limine and uACPI
are required on both platforms. That bootstrap used aarch64 QEMU virt/KVM on
spark-3 and x86_64 q35/TCG on spark-2. See GOAL.md for current runner roles.

Strictly 4KiB pages are required and verified after owned-table takeover on both
targets. Inherited boot mappings are replaced before heap use. BOOT-4K,
BOOT-STATIC and BOOT-UNSAFE are retired with independent approval; their old
assumptions may not be reused for runtime drivers or components.

## I1–I12: evidence and remaining work

| Invariant | Current evidence / automated scope | Pending acceptance |
| --- | --- | --- |
| I1: one address space, direct calls | Native service traits and genuine ARM/x86 browser/C++ execution use direct calls; no process transport was added | Whole-image trap audit and call benchmark; no ≤20 ns claim |
| I2: typed ownership | Owned frames/mappings, device/DMA leases, HTTP events, browser task captures and Interaction batches | End-to-end copy accounting and general exchange lifetime proof; HTTP delivery still copies; the new ARM surface path retains native storage directly |
| I3: restartability | Accepted owned filesystem panic cleanup and two restarts; native thread join/reclamation | Browser Exit quarantines the component and halts; application kill/reload and general restart remain absent |
| I4: device-class traits | Serial pair; input/net/display interfaces, genuine x86 virtio input/net, and ramfb/virtio-gpu displays with shared conformance | Block/audio classes and second input/net implementations with conformance suites |
| I5: address/DMA types | Distinct address domains; actual-root inspection; device-bound DMA; x86 owned map/protect/unmap and retired reservation reuse | Broader DMA platforms, mapping fault probes and general runtime acceptance; finite capacities remain |
| I6: platform isolation | Board-specific launch attestation, ACPI/PCI inventory and architecture backends have scoped reviews | Whole-current-tree audit of platform assumptions and removal/replacement of QEMU board |
| I7: retained scene graph | Geometry/images/clips and CPU renderer; genuine browser surface and system preedit in actual QMP captures | System and genuine browser resizing have x86 guest proof; launcher, broader node/output coverage and alternate renderer acceptance |
| I8: directly called services | Native filesystem, network/HTTP and system IME/clipboard use typed calls and owned results | General session/capture services and cross-application interaction |
| I9: specification-driven drivers | Serial SPEC and architecture SPECs; later drivers have normative ADR references and scoped reviews | Per-driver SPEC.md coverage and complete conformance/fence audit |
| I10: personality-only POSIX | POSIX encoding resides in personality adapters; native backend contract uses typed capabilities | Native contract extracted inward in ADR0084; kernel image still explicitly composes personality crates and needs a separate enforced boundary |
| I11: bounded unsafe | Exact source ceilings and scoped audits; latest x86 command passes source policy | Independent review of ADR0083 retirement change and whole-current-tree review; lexical count does not prove safety |
| I12: measured performance | Allocator/font measurements diagnose one bottleneck | No Linux-relative benchmark suite, thresholds or hot-path performance acceptance |

This table records current evidence, not milestone acceptance. The detailed
[completion-gap inventory](audits/2026-10-27-goal-gap-inventory.md) distinguishes
the passing finite x86 demo from the original larger acceptance contract.

## Executable source policy

Run from any directory with Python 3.11 or newer:

```sh
python3 /home/crab/Projects/AluminOS/scripts/arch-check.py
python3 /home/crab/Projects/AluminOS/scripts/test-arch-check.py
```

The parent harness owns cargo xtask integration. `--root PATH` selects a checkout
or regression fixture. Exit 0 means only the implemented bootstrap source checks
passed; failures exit nonzero. The tool never claims all native invariants hold.

arch/layers.toml declares the current milestone, exact crate dependency allowlists,
host tooling exceptions and vendored source provenance. New crates fail closed
until registered. Cargo dependency tables (including target, build and dev tables)
are inspected and package renames resolved. The present direct manifests are
supported; member dependencies with `workspace = true` fail closed, including
allowed aliases and paths, until workspace inheritance has explicit policy support.
Unused declarations in a virtual workspace manifest are not resolved or checked.
This is not a resolved Cargo graph or transitive
supply-chain audit. Native serialization crate names are a narrow warning fence,
not a proof of owned communication. The current `kernel` image crate explicitly
allows personality dependencies and instantiates their adapters. The reusable
memory/platform/scheduler cores do not have those dependencies, but that alone
does not satisfy the original blanket inward-dependency rule. ADR0084 now owns `NativeServices` in dependency-free `services/native`; the libc
runtime re-exports it and the native backend imports it directly. Its API is
typed and has no native fd/errno dispatch. A separate image composition boundary
still requires a structural change and review. The present allowlist pass must
not be reported as proof that I10 is complete.

unsafe_budget.toml records exact initial numeric ceilings per source file, a finer
subdivision of each crate's budget. It counts `unsafe` tokens in declarations,
blocks and attributes, including tests and host Rust. Comments and literals are
masked, including nested block comments and raw strings. Decreases pass; do not
regenerate higher ceilings to make a failure disappear. Increases need an ADR
and independent review. Zero-budget files need an entry too; removed files leave
stale-entry errors. This does not measure C/assembly risk or enforce the future
forbid(unsafe_code) requirement in ordinary native crates.

Only the explicitly registered vendor subtree is excluded from first-party source
rules. Its upstream URL and pinned revision must occur in its provenance document,
and its license must exist. Unregistered vendor source fails. The local C bridge
is not vendor-exempt. These checks do not hash upstream contents, verify license
terms or review patches; vendor README/patch review remains mandatory.

The lexical architecture check catches target dispatch identifiers and assembly
outside the allowed platform/host paths; cfg(test) remains valid. Generated output,
macro expansion, dynamically included source, foreign build dependencies and Rust
semantics are not inspected. Only checkout-root `target/`, `.git/`, `__pycache__/`
and `.venv/` directories are excluded as output or metadata; source must not live
in these reserved roots. Identically named nested directories are checked,
including source budgets and crate registration. Custom output locations are not
automatically exempt. This lint is intended to expose common drift, not resist
an adversarial change to policy or prove hardware behavior.

HACKS.md contains one JSON ledger. Expiry is inclusive: at current M1, an M1 hack
fails. The declared stage must advance before next-milestone work. The checker has
no trusted history, so it cannot prevent lowering current_milestone or extending an
expiry in an edit; review must reject such changes without actual justification.
No ledger entry suppresses source-rule errors. Deletion requires the actual fix.

## Decisions and review

ADRs 0001–0005 are accepted for the M0 bootstrap scope only, including the pinned
uACPI barebones/SPCR choice, q35 injection, static single-CPU scratch mappings and
bootstrap panic policy. See adr/0001-single-address-space.md,
adr/0002-component-model.md, adr/0003-firmware-and-platforms.md and
adr/0004-bootstrap-memory.md. Independent acceptance is recorded in `audits/2026-10-26-bootstrap-final.md`.
ADR-0006 is accepted for the verified owned-memory bootstrap. ADRs 0007/0008
cover the RAM filesystem and bounded heap. ADR-0009 and the component unwind
acceptance audit resolved BOOT-ABORT for owned filesystem cleanup and restart.
Later thread-aware application recovery remains unproven. Native browser
execution now has the finite x86 evidence above; the earlier scoped retirement
does not establish browser recovery.

## Policy verification record — 2026-10-26

Tests were written first and run on spark-2 in the isolated directory
`~/Projects/AluminOS-policy-tests`. The first 13 tests failed because the checker
was not yet implemented. After implementation all 13 passed, along with the
repository source-policy check. The final expanded suite has 16 fixture tests,
covering forbidden/allowed architecture placement, cfg(test), expired and newly
reached milestone hacks, unsafe growth/new files/literal masking/decreases,
POSIX identifiers, reverse personality dependencies, renamed serialization
packages, unregistered vendor source, provenance omissions and malformed ledgers.
Final spark-2 run: **16/16 tests passed** (0.351 s); repository source-policy
check passed. No QEMU build,
benchmark, desktop test or M0 acceptance is claimed by these host policy checks.
