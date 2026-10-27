# AluminOS roadmap

Current goal: genuine native Ladybird on ARM/KVM renders correctly, opens Google
over real HTTPS, performs a search and completes a pinned official Speedometer
run with retained results/configuration. Host-served HTTPS and the historical
x86 desktop interaction are prerequisites, not current browser acceptance.
Targets remain aarch64 QEMU virt/KVM and preserved x86-64 QEMU q35/TCG.
Development uses spark-2/spark-3; spark-1 is additionally authorized for QEMU
setup and tests (2026-10-26). No real hardware in this phase.

**Current user direction (2026-10-27): measured subsystem improvements.**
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
