# AluminOS roadmap

Goal: one command per target builds, boots and verifies a windowed desktop running
native Ladybird against a real host-served HTTPS page, with system IME and
clipboard. Targets are aarch64 QEMU virt/KVM and x86-64 QEMU q35/TCG.
Development uses spark-2/spark-3; spark-1 is additionally authorized for QEMU
setup and tests (2026-10-26). No real hardware in this phase.

**Current user direction (2026-10-27): prioritize ARM/KVM for fast development,
performance bottlenecks and missing features.** This supersedes the earlier
x86-only restriction. Spark3 has an ARM host, accessible `/dev/kvm`, and the
existing QEMU virt backend selects KVM. Preserve the x86 work; stop repeating
fine-grained IME/clipboard acceptance runs during the ARM port.

Immediate order: restore a current ARM boot baseline; port owned virtual views,
libc TLS/startup and runtime hooks; admit native input/network on the actual ARM
firmware; bring up the current browser; measure startup/painting and then fill
terminal/launcher/settings and lifecycle gaps. The browser is currently explicitly
x86-only—ARM KVM availability alone does not make that stack portable.

Fast iteration: `scripts/remote.sh run --target aarch64 --case pass` builds and
runs one selected guest with normal provenance and outcome checks, explicitly
recording that host suites were skipped. `test` retains its complete checks.

Status is evidence-based: **verified** means the stated scope passed its checks;
**implemented** may still need guest integration. Neither means the whole goal
is complete. Update this file when a feature lands, a guest result changes, or a
new prerequisite is discovered. Keep checks focused on changed behavior and real
blockers; do not repeat passing checks without a reason.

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
| System-owned retained scene graph | Verified x86 native browser surface, system preedit overlay and actual QMP captures | Broader renderer and display-driver coverage |
| Windows, focus, shortcuts and pointer/keyboard input | Verified x86 dragging, opt-in corner resize and native browser physical input; observed DOM focus gates keyboard sequences | Broader shell and cross-application interaction |
| Text shaping, fonts and system IME | Verified x86 system dead-acute composition in genuine Ladybird: transient preedit then café | Broader shaping, grapheme handling and additional IME engines |
| System clipboard and copy/paste | Verified physical Ctrl+C/Ctrl+V transfers café between genuine Ladybird textareas through the system clipboard | Cross-application clipboard acceptance |
| C/C++ toolchain and libc personality | Actual x86 guest executes genuine AK String/LibURL through 24 native personality exports: IFUNC resolution, 8 constructors, 572-byte TLS and successful task return after host HTTPS. QMP desktop capture and independent finite runtime review pass; original aggregate host-cache failure and separate corrected host pass retained | Genuine browser integration is verified below; general ABI/library compatibility and lifecycle remain open |
| Browser resource image and dependency sysroots | Verified x86 76-archive linked browser, authenticated 77-file resources, actual activation and rendering | Broader resource and browser compatibility |
| Native Ladybird platform/frontend | Fresh one-command x86 build/boot/HTTPS/render/IME/clipboard demo passes; ordinary rejected input survives | Independent final runtime review; general lifecycle/restart and sustained operation remain open |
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

### Paused ARM runtime-hook checkpoint (2026-10-27)

ARM foreground identity/IRQ-depth checks and retained display redraw are
implemented. Fresh display run `run.hnH7XB9v` compiles and reaches redraw, then
**fails** ordinary PCI claim with `BusMasterEnabled`; no screenshot acceptance.
[Exact checkpoint and resume details](tests/arm-runtime-hooks/README.md).
Next concrete blocker: establish ARM firmware/launch handoff for input and network
without bypassing BME admission. No firmware patch/build has been started.
User requested stopping at this checkpoint until more usage is available.
