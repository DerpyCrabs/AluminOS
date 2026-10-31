# Parallel ARM desktop integration

## Current four-lane continuation (2026-10-31)

The latest request authorizes continuous prioritized improvements and extends
the earlier three-lane arrangement to four GPT-6.1 Sol T3 worktree agents.
The coordinator reviews and integrates ordinary single-parent commits on main,
then sends each integrated SHA to remaining agents for rebase and affected
verification. No merge commits. All four machines were reachable with KVM
available at setup; this is infrastructure evidence, not guest acceptance.

| Track | Runner | Local worktree suffix | Dedicated remote source tree |
|---|---|---|---|
| Performance and interactive scheduling | spark-1 | `t3-e47bbcd0` | `~/Projects/AluminOS-perf-20261031-t3-e47bbcd0` |
| Workspace UI and themes | spark-2 | `t3-688be682` | `~/Projects/AluminOS-workspace-20261031-688be682` |
| Derp apps and server connectivity | spark-3 | `t3-c2806582` | `~/Projects/AluminOS-apps-20261031-c2806582` |
| QEMU devices and dynamic resolution | mind | `t3-d4420fc8` | `~/Projects/AluminOS-platform-20261031-d4420fc8` |

Each lane and the coordinator have an active goal. ARM execution stays on
Sparks; x86 execution stays on mind. Spark2 may prepare authenticated x86 inputs
without executing x86 guests/tests. Coordinate shared files before edits.
The apps lane owns native server-choice/feed-generation composition; the
performance lane owns dispatcher handoff, scheduler and runtime hot paths;
the UI lane owns shell assets/window policy; the platform lane owns drivers
and board integration. Preserve explicit surface/DMA completion and direct
typed native services.

Initial priorities are deadline/event-safe idle handoff, real tiled/floating
workspace and maximize/restore plus derp themes, app feed/lifecycle and genuine
external/in-OS server selection, and inventory-based QEMU mode/input recovery.
These priorities do not narrow the full request. The copied Linux backend is
currently host-side; native adapters alone do not prove an in-OS server.
Preserve raw evidence under ignored output directories and record concise
verified results after review. Earlier allocations and acceptance below remain
historical context until replaced by current evidence.

Current user scope: 2026-10-31. This plan records acceptance and coordination,
not implementation success. Earlier x86-only and Spark restrictions are
superseded for this work. Current UX baseline ownership is ARM tests on the
Sparks and x86/KVM tests on `mind` only; preserve historical x86 evidence.
See [the baseline goal](../tests/desktop-ux/GOAL.md) for the current workload.

## Work ownership

| Track | Runner | Local branch | Remote source directory | Ownership |
|---|---|---|---|---|
| Desktop | spark-2 | `t3/ladybird-desktop-shell` | `~/Projects/AluminOS-shell-ec5c1a1b` | `ui/`, shell embedding, browser guest wiring |
| Apps | spark-3 | `t3/derp-media-app-integration` | `~/Projects/AluminOS-derp-7715dbfc` | derp integration and additive browser service bindings |
| Platform | spark-1 | `t3/spark1-virtio-display` | `~/Projects/AluminOS-platform-d72254c1` | drivers, board, lower runtime and platform tests |

The parent owns integration, scope documentation and `ui/shell-web` assets.
Apply reviewed subagent changes and create ordinary single-parent commits on
`main`; do not integrate subagent branches using Git merge commits.
Coordinate shared files
before edits. Each worker commits in its isolated local worktree and deploys
only to its dedicated remote source tree. The reviewed remote wrapper admits
explicit Spark runners and forwards closed profile settings literally; ongoing
track runs continue to use their dedicated source and evidence directories.

Spark-1 runs personal services. Initially its available memory limited the guest
to 2 GiB. At the user's request, the parent stopped its `glm53-flash-tf` LLM
container; verified available memory increased to 115 GiB. The platform track
may now qualify an explicit 8 GiB browser/audio guest on its own runner, retaining
the earlier 2 GiB OOM result. Preserve other services and use two build jobs.
Spark-2/3 builds use at most eight jobs. Use nightly-2026-10-26 and explicit
`--target aarch64` guest cases.

## Integration contracts

The desktop owns window and browser-view identity, lifecycle, focus and retained
content composition. Apps consume that public API rather than creating a second
window registry. The platform exposes typed display-mode changes; the desktop
consumes them without depending on virtio registers or QEMU protocols.

Retain the existing Image/SurfacePool ownership model. Presentation must distinguish
CPU readers, device DMA and host-resource completion before reuse. Mode changes
must safely retire old backing and update shell geometry and input coordinates.

The current browser entry has singleton NativeView and interaction state. Do not
initialize the engine twice or assume a registry alone proves multiple browser
windows. The UI embedding must coexist with unchanged browser engine semantics;
actual simultaneous rendering and input are acceptance requirements.

The parent reviews each completed diff and its regression/guest evidence before
integrating. After every integration commit, notify remaining workers with the
commit SHA; they rebase and repeat affected checks. Keep raw results, including
failures, under ignored `target/` or `artifacts/`. Documentation holds concise
results and reproduction commands, not run dumps.

## Full-request acceptance

The full request remains open. Component evidence below does not replace the
combined guest gate. Compilation, host mocks, a window registry or a static web
page alone do not prove guest acceptance.

| Requirement | Required evidence | State |
|---|---|---|
| Three parallel Spark workflows | Separate source trees, goals, runner allocations and actual ARM build/test runs on each host | Verified setup; all three continue |
| Bugs and glaring omissions | Concrete defects, failing regressions before fixes, passing regressions and relevant ARM guest checks after fixes | Multiple reviewed fixes; current input/lifecycle defects remain open |
| Ladybird desktop UI | EffectWeb/Effect source and built assets; live Ladybird-rendered panel/decorations; launcher, move, resize, focus and browser chrome exercised in ARM guest | Panel, popup, move/resize verified; browser chrome/lifecycle incomplete |
| Browser composition | Shell and browser views render together with distinct identities, correct input routing, retained content and explicit completion/reuse tests | Retained composition, further-view close and shared form input/clipboard verified; navigation/history and broader editor support remain open |
| derp applications | Original reference project untouched; actual copied/integrated apps launch in Ladybird windows; meaningful Linux-client integration operations verified in ARM guest | Native launch and text opening verified; lifecycle/other app workflows open |
| QEMU devices and resolution | Inventory-based gap assessment; needed drivers with specification coverage; mode changes exercised with rendering and input updates; executable regressions | GPU modes, all-view Page viewports, usable-area titles, unsupported-mode recovery, scoped post-mode media/audio and isolated block RW/RO verified; full combined lifecycle remains open |
| Performance | Reproducible matched before/after measurements of changed paths, retained raw data and failures; matched Linux guest comparison for any Linux-relative claim | Exact-damage improvement measured; no Linux-relative claim |
| Architecture | Diff review and executable policy checks showing one process/address space/privilege level, direct typed native services, no guest Linux/Wayland/portals/security boundary | Scoped source/ownership checks pass; combined audit open |
| Combined acceptance | Integrated revision boots on ARM and exercises shell, browser, derp app lifecycle and display-mode changes together; rendered result inspected | Open |

`~/Projects/EffectWeb` and `~/Projects/derp-media-server` exist on the coordinator.
`~/Projects/derp-workspace` was absent at initial inspection; the user cloned it
during this work. Parent read its shell frame/layout/taskbar and theme at revision
`e6a69a15ae785526dd2603503f6e5ccb5658308d`. Its native-owned state and web chrome
are design references; its Linux/Wayland/CEF/wire implementation is not an
AluminOS dependency. Never edit reference projects as a side effect of integration.

## Coordinator regression: fresh-checkout QMP tests

The QMP library tests included an ignored historical benchmark log at compile
time. A source-only ARM checkout on spark-2 reproduced the missing-file compile
failure. The test now consumes a three-message synthetic protocol fixture in
`xtask/tests/fixtures/`, retaining the reset/quit lifecycle assertions without
requiring or claiming a benchmark replay.

On spark-2, nightly-2026-10-26, one build job:
`cargo test -p xtask --lib qmp::tests` passes six tests; the existing real-QEMU
smoke remains ignored. The isolated source tree is
`~/Projects/AluminOS-parent-qmp-fixture`. Red/green output is retained on the
coordinator under `target/parallel-arm-integration/qmp-fixture/`. This result
proves test reproducibility and protocol regressions only, not guest UI behavior.

## Reviewed worker checkpoints

The source snapshot fix (`4dd819b`) excludes root `artifacts/` and `.cache/`
and all-depth Cargo `target/` output. Nested deterministic fixture directories
remain included and retained symlinks remain rejected. Parent inspected the
ARM red/green output and verified all three snapshot tests on spark-3. No tracked
source currently lives under a `target/` directory.

The native window lifecycle checkpoint (`6a58534`, metadata `6de822b`) restores
focus on close, raises retained content on explicit focus, and gives reopened
windows fresh view identities and retained geometry. Parent reviewed the diff,
ADR0124, ARM/KVM input result, full-raster checks and the rendered capture. Merge
`711f1dc` integrates these checkpoints. The actual guest command was
`cargo +nightly-2026-10-26 xtask run --target aarch64 --case input --timeout 180`
on spark-2 in the desktop source directory. Its retained run is
`target/xtask/logs/run-1793396392135146317-2738402/` there; coordinator review
artifacts are under `target/parallel-arm-integration/shell-review/`.

This checkpoint does not implement Ladybird shell rendering or multiview. Apps
can now bind the shared Registry while the desktop track implements embedding.
The default ARM activation freezer has a historical source-lock mismatch;
`tests/virtio-gpu/STATUS.md` documents the previously accepted explicit
`osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c`
candidate. Its use retains pin validation and does not repair the stale default
closure or establish that a small-memory browser profile can run that bundle.

Source policy initially failed four stale base registrations: two zero-unsafe
files, TLS's existing RSA verifier dependency, and a browser-services test's
native network dependency. Exact registration corrections (`904a429`) restore
the bootstrap source check; all 26 policy regressions pass. This is source-policy
evidence, not a complete runtime architecture audit.

The platform mode milestone (`f309e05`) is integrated. Parent reviewed its
specification/ADR, typed API, event acknowledgement ordering, retained resource
and full-repaint behavior, failure tests and VNC/QMP regression script. The real
ARM/KVM frozen driver hash matches the commit. Parent independently checked every
captured RGB pixel at 800x600, 1280x720, 640x480 and 1024x768, inspected the
rendered result and read the passing ARM input guest result. Exact commands,
negative no-op-poll run and retained failures are in
[the Spark1 record](../tests/virtio-gpu/PLATFORM-SPARK1.md). Coordinator inspection
artifacts are under `target/parallel-arm-integration/platform-review/`.

This proves driver mode switching, not live shell/browser adaptation. Shell
consumption of the mode API, damage/performance measurements and audio output
needed by actual media workflows remain open. A host-served media backend avoids
a block-driver prerequisite for its ordinary server-side file operations; it
does not establish native audio/video or picker/export support.

The native PCM milestone (`caf190c`) is integrated after scoped parent review
of the typed Playback contract, device/queue state and failure retention,
distinct PCI handoff, specification references, private QEMU completion-length
patch and separate pinned diagnostic launch. Parent checked the latest frozen
trait/driver hashes against the commit, inspected its panel capture, read clean
QMP shutdown and independently examined the actual host WAV: 10584 stereo
44100Hz frames after host resampling, 10440 non-silent left samples and maximum
channel sum magnitude1. The ARM verifier reports479 tone crossings. Full
reproduction, negative controls and retained failures are in
[the audio record](../drivers/audio/VERIFICATION.md). Coordinator review files
are under `target/parallel-arm-integration/audio-review/`.

This was device playback acceptance. The subsequent decoded-WAV consumer below
qualifies a browser/audio flow; actual derp media controls and combined shell/app
qualification remain open. No native component gained a process, address space
or service protocol.

## Integrated app regression coverage

The default and explicit Browser host checks now run the independently
workspaced `apps/derp` and `personality/derp-desktop` tests. This covers shared
window identity, app lifecycle and the actual native C ABI, including retry
after stop-task admission fails. On spark-3, the complete
`cargo +nightly-2026-10-26 xtask host-test --target aarch64` command passed,
including ten app tests and the boundary test. Raw output is retained at
coordinator `target/parallel-arm-integration/host-checks-arm.log`; source ran in
`~/Projects/AluminOS-parent-apps-review`. This does not establish guest app usage.

The resolved-open frontend overlay (`6f26010`) is integrated after parent review
against Qt's existing host resolver and the copied frontend's API client. Its
optional native callable receives typed metadata after ordinary host HTTP;
legacy Qt opening remains available. Parent matched source hashes to the ARM
three-test result and the 835ms real frontend build, retaining the legacy-only
negative and asset provenance under
`target/parallel-arm-integration/derp-resolved-review/`. The native callable and
actual guest window launch remain separate acceptance work.

Parent visual review corrected a shell diagnostic false negative: the retained
`physical-composition01/page-146.ppm` on Spark2 shows the real Google body under
the EffectWeb panel/title, despite zero matches for the historical exact logo
blue. The no-UI11 capture also renders Google with a different logo palette.
These images and pixel counts are retained under coordinator
`target/parallel-arm-integration/shell-raster-review/`. They narrow the next
diagnostic; they do not prove populated-body popup interaction or full shell
lifecycle. The shell track is adding source/output comparisons with blank and
occlusion negative controls before its embedding checkpoint is accepted.

Shared composition access (`5ec82c6`) is integrated. BrowserOwner now lends the
existing Desktop and one persistent Registry under its owner/Host mask; the
Registry adopts the actual boot window/view and reserves view2 for the shell.
Parent source review matched the field/allocator/adoption statements to the
executed no-UI11 source snapshot. Seven ARM lifecycle regressions and source
policy pass; output is retained under
`target/parallel-arm-integration/owner-registry-review/`. This publishes the app
adapter dependency, not factory/quiescence or app guest acceptance. Foreign work
must run after the native borrow ends, and failed view creation must roll back
the unpublished native window without relying on a nonexistent producer.

The remote wrapper now excludes root artifacts/.cache and every nested Cargo
target directory, matching the source snapshot's cache policy. A real-rsync ARM
host regression fails before this fix and passes afterward, retaining nested
firmware artifacts and deterministic fixture directories. Its SSH/Cargo endpoints
are test fixtures, so it launches no guest. Raw results stay under ignored
target/parallel-arm-integration/remote-deployment-review/. Runner selection and
the historical demo route remain unchanged at this checkpoint; the integrated
ARM desktop demo will use the separately qualified combined profile.

Subsequent wrapper transport work admits explicit ARM runner selection and the
existing GPU/scanout/audio cases. It forwards required runner-local profile
settings literally across SSH, preserving candidate validation and limiting
Spark1 to two build jobs. The ARM regression executes the real remote body with
fixture Cargo and rejects unsupported runner/architecture pairs; paths with
spaces, quotes and substitution syntax retain their exact values. This is
transport evidence, not combined desktop/media acceptance. Parent red/green data
stays under ignored target/parallel-arm-integration/remote-profile-review/.

The genuine browser PCM checkpoint (`3f94b90`) is integrated after parent review
of the callback worker, twelve unsafe FFI/owner sites, immutable staged PCM,
device retirement and explicit single-CPU profiles. Parent authenticated the
frozen v6 object/source/compiler and all descriptor archive/bridge/resource
hashes, inspected the Ended capture, read real HTTPS source delivery plus
physical-click/clean-quit evidence, and independently verified19460audible stereo
frames at440Hz. Exact reproduction, the2GiB OOM, original-hook negative and
startup-fidelity red remain in [the consumer record](../personality/browser-audio/README.md).
Coordinator copies are under `target/parallel-arm-integration/browser-audio-review/`.

Parent corrections (`71376d5`) prevent an inherited object path from defeating
the original-hook negative and make both new fixture contracts consistently
declare18443. Both ARM regressions fail before correction; the complete xtask
suite, object freeze, Busy-retention/mutation, waveform controls and source policy
pass afterward. This is scoped decoded-WAV qualification; native app media,
discard/destruction and the integrated shell/app guest remain open.

## Current reviewed integration

The periodic source audit through `7fa1b3a` is recorded in
[the integration delta review](../audits/2026-10-31-desktop-integration-delta.md).
Five explicit ARM block profiles now have independent driver/host tests and
whole-disk/boot-image verification, including labelled injected-observation
controls. This adds sector I/O, not a filesystem or general storage acceptance.
Combined resize exposed a separate defect: native window bounds reflowed while
only the primary browser received a viewport resize. The reviewed mode fix now
queues every live nonclosing producer, including unchanged extents, and preserves
Busy commands across a later mode. Four real mode-only57 captures match actual
Page viewport observations and retained/scanout pixels. Backing size alone was
an inadequate original oracle; the stronger controls retain that correction.
The geometry-aware completed-player verifier now qualifies the fresh05 full
post-mode media input/PCM/WAV/Ended/quit branch, independently replayed by the
parent. Panel usable-area layout, combined close/reopen and video remain open.

Main through `6a208f9` includes the EffectWeb/Ladybird panel, retained browser
composition, physical popup/title move/corner resize and the one-Registry app
adapter. The native snapshot reports real z-order, roles, geometry, title and URL.
Physical app launch/render and two successive native-X retirement cycles pass,
including renderer join, FIFO completion and continued primary/shell interaction.
Keyboard close/reopen, browser creation/navigation, per-view Interaction/IME and
combined media/mode-change workflows remain required gates.

Parent ARM regressions corrected generic Busy input loss and title focus routing,
and checked the adapter's rejected-capture cleanup, NeverStarted-only rollback,
partial-start retry and mutation notification after composition borrows end.
The real host SSE proxy regression passes without changing guest transport
bounds. Reference EffectWeb and derp-media-server tracked hashes remain unchanged.
Scoped source and language-boundary review is recorded in
[ADR0128](../adr/0128-ladybird-desktop-embedding.md) and
[the app audit](../audits/2026-10-31-derp-language-boundary.md).

Native audio now additionally qualifies physical pause/drain/replay/resume,
source replacement/worker handoff, explicit device pending-DMA discard/reopen
and lossless FLAC decode with complete waveform/Ended checks. The public
PlaybackStream pending-discard method is now independently reviewed in a
separate diagnostic interleaving; combined shell/derp media/video remains open.
The complete ARM xtask suite replays retained lifecycle, source
replacement and final-raster data; nine sound tests and real TLS/range controls
pass. Exact run paths and limits are in
[the consumer record](../personality/browser-audio/README.md) and
[device inventory](../drivers/audio/VERIFICATION.md). Parent review output stays
under ignored target/parallel-arm-integration/{media-review,derp-boundary-review,
shell-embedding-review}/.

Native launch `native-launch-green03` on Spark3 physically opens the launcher and
Derp tile, creates independent view3, and delivers the native root target through
ready/onOpen. Parent strict replay finds fifteen distinct successful module
assets, matches retained body/overlay samples to actual QMP004, and inspects the
real Favorites/MostPlayed and PNG/text/WAV file list. All five reviewed native
adapter/binding/factory source hashes match the frozen run. Exact guest:
`run-1793404872370933073-1256090/`, child
`aarch64-browser-gpu-1793404906665876967-1256090`; coordinator review is under
ignored target/parallel-arm-integration/derp-native-launch-review/guest03/.
This finite launch diagnostic intentionally stops before teardown. Native app
input, further-view chrome, close veto/drain/reopen, image/media and combined
mode-change acceptance remain open.

Cold native-interactions10 separately verifies actual text opening after the
Fetch framing fix: physical file selection/Enter in app3 performs the real
resolve POST and text GET, then native view4 receives ready and renders
arm-notes.txt with its expected document text. Parent checks the exact frozen
native sources, image manifest and retained-body/overlay against QMP025, and
inspects that render. The replay preserves the original image and authenticates
each copied FAT entry; only a fresh generated boot-time scalar changes. Original
source run: `run-1793406011268644912-1468587/` on Spark3; replay data:
`artifacts/derp/native-interactions10/`. Parent data stays under ignored
target/parallel-arm-integration/derp-native-text-review/.
The result deliberately keeps close/veto/reopen/media false: the attempted
coordinate opened text settings because embedded presentation has no close
control. Actual native close and the copied shortcut adapter remain separate.

Replay-input review subsequently found that the GPU, browser-mode, shell and
app replay helpers copied the previous run's writable firmware VARS. Cold10's
post-boot VARS hash differs from the contract's pristine template. Earlier
captures remain scoped UI/device observations; full closed-launch interaction
acceptance requires the corrected fresh-template repeat. All four helpers now
copy the pinned template from the original invocation's immutable source,
verify its hash and record new writable-copy provenance, with no fallback to
post-run variables. ARM regressions reproduce the old copy and reject missing,
changed or linked templates; the real frozen template also passes. Parent raw
data stays under ignored target/parallel-arm-integration/replay-firmware-review/.

The copied native shortcut adapter now handles Ctrl+W/Ctrl+N and optional
Ctrl+Shift+T. Reopen admission uses the shared app identity and saved geometry
with a fresh ViewId. Rejected enqueue leaves history intact; a factory result
of NeverStarted rolls an attempted reopen back into history. Partial producers
still require the existing stop barrier. Empty history is a successful no-op,
matching the Qt client. Parent ARM verification passes fourteen policy tests,
the exported-boundary test and the production-owner adapter test; retained
history-loss and empty-history mutations fail. This establishes native admission
and rollback, not physical close/reopen acceptance. Review artifacts are under
ignored target/parallel-arm-integration/derp-reopen-review/.

Combined desktop audio now has a scoped positive observation on reviewed
base9968186: one physical file activation creates view4, resolves and fetches
the actual four-second arm-tone.wav, and completes192480 native PCM frames.
Parent checks six frozen native source hashes, the normal v6 platform-object
identity, the independent host waveform (155680 audible frames,440Hz,
opposite stereo channels), and the final rendered player at0:04/0:04.
Frozen Spark1 run: `run-1793408100835660209-188492/`; parent data:
ignored target/parallel-arm-integration/desktop-media-audio-review/.
This does not qualify video or lifecycle. Actual H264/AAC playback separately
reproduces decoded audio with black video: the pinned CPU Gfx port has no YUV
presentation path. No strong-symbol replacement, engine archive or active pin
change is accepted to hide that limitation. The combined case remains unverified.

The reviewed UI-only retirement fix tracks each PageClient's native request IDs,
delivers cancellation through the existing completion bridge, stops snapshotted
public Fetch controllers, then uses normal post-pump GC/renderer join and an
owner FIFO barrier. It changes no engine archive or private GC state. Parent
matches five frozen native sources and pristine VARS provenance in scoped-close01,
checks ordered removal of views3/4 and inspects the restored primary page.
The cancellation-only negative differs from pristine37 in ShellView.cpp and
never reaches collected/barrier/closed. Source40 run:
`run-1793408985809508148-937372/` on Spark2. Parent ARM20 input, three shell-oracle,
two firmware controls and the integrated bare kernel/eight C++ objects pass.
Review also rejects unsupported or empty browser viewports before bounds mutate;
the 36-pixel outer-height regression fails without that guard. Parent output:
ignored target/parallel-arm-integration/shell-retirement-review/.
This qualifies app-native-X retirement and continued primary/shell interaction;
close veto, keyboard close/reopen, per-view Interaction/IME/clipboard, browser
creation/navigation and combined media/mode-change gates remain separate.

The copied file-paste adapter uses ordinary host file jobs while the native
boundary owns clipboard snapshots/generations. Its corrected implementation is
a separate helper at all three paste call sites; it never assigns read-only
native methods. Parent ARM tests pass with frozen bridge objects, pending/conflict
jobs, failed-transfer close veto and matching-success completion. The actual
blank-startup failure from the withdrawn method assignment is retained. Original
Qt behavior remains the fallback. Guest copy/move, close flush and multiwindow
SSE progress remain open; these five tests establish only the adapter contract.
Parent data: ignored target/parallel-arm-integration/derp-paste-review/.

Scoped combined audio close/reopen now passes with the authenticated
SHORTCUTS-only frontend. Physical Ctrl+W cancels view4, retires and closes its
PCM worker before the FIFO/native-removal barrier, and restores the library.
Ctrl+Shift+T preserves AppWindowId3 with fresh ViewId5 and a distinct worker that
plays the full file. Parent ARM checks the actual partial-old/full-new waveform,
both retained/scanout matches, completed player, seven frozen native source hashes
and the stricter worker-before-barrier ordering. Frozen Spark1 run:
`run-1793409800954704877-299686/`; parent review:
ignored target/parallel-arm-integration/desktop-media-handoff-review/.
This establishes the finite audio app handoff, not normal text-editor readiness,
clipboard/picker workflows, video or full combined-case acceptance.

Normal-frontend cross-window clipboard now has scoped guest acceptance through
the visible Paste control. Cold29-toolbar physically selects/copies in view3,
pastes into view4, cuts there and pastes back into view3. Parent authenticates
eight frozen native source files, pristine VARS, the actual executed harness,
two completed host jobs and unchanged/moved payload hashes. The final directory
scanout matches retained body/overlay and visibly contains Source plus keep.txt;
an additional Paste creates no host request. The published harness differs from
the executed one only by rejecting reused fixtures and keeping unique captures.
Independent ARM checks cover those pre-VM rejections and five existing oracle
controls. Data: ignored target/parallel-arm-integration/derp-clipboard-guest-review/;
guest replay: artifacts/derp/native-clipboard29-toolbar/ on Spark3.
Ctrl+V after navigation, failed-transfer close veto, four usable app views with
primary progress, normal text-editor readiness and picker/export remain open.

The UI-only PageClient now shares the original system Interaction service,
clipboard and IME. Primary host notifications still forward exactly once;
owned live UI views receive their own frontend state and retired UI views ignore
late callbacks. Normal-input63 qualifies real primary/UI form edits, revision
vetoes, cross-view accented text/clipboard, native preedit and semantic Chinese
transfer, real secondary-browser retirement and resumed primary input. Parent
ARM tests, exact frozen-source checks and scanout inspection pass. Chinese page
glyphs remain tofu. Stateful CtrlL after close now has a separately verified
native focus repair; contenteditable, navigation, history and primary close
remain separate open work.

The bounded native app feed consumer and copied Effect adapter are source-reviewed
with independent ARM policy/boundary/owner, real Effect-finalizer and C++ checks.
Actual four36 has four distinct usable Source-directory views with one app SSE,
preserving the ordinary primary SSE and existing transport bounds. Parent checks
the frozen sources and actual per-view retained/QMP frames. Its primary Reload
probe fails an explicitly unsupported operation, and later Loading failures
remain preserved. The subsequent four40 finite content probe also qualifies
ordinary primary HTTP/input and title-X leader retirement/handoff: old transport
finish and renderer collection both precede FIFO/native removal and the new
source. Its test-only HTML delta is explicit; app JS/CSS stay unchanged. Parent
authenticates twelve frozen native sources and six scanouts, inspects primary
success/survivor pixels and runs14 ARM oracle plus2 fixture controls. The newer
post-handoff directory workflow fails readiness in41 and remains unqualified.
Leader veto, live unsubscribe drain and reliable lazy-view readiness are still
required. Parent raw review:
ignored target/parallel-arm-integration/{shell-input-review,derp-feed-review}/.
The four40 review is under ignored target/parallel-arm-integration/derp-feed-four-review/.

The parent independently compiled the focus repair on ARM and replayed focus71's
exact production sources and selected-address scanout. A disconnected decoration
focus target is repaired only during successful privileged desktop activation;
connected editor/button focus and ordinary pages keep their existing behavior.
Parent data: ignored target/parallel-arm-integration/shell-focus-review/.

Native shell frames now reserve the panel's40px usable-area boundary, together
with consumer suspension for unsupported physical modes. These changes were
reviewed together: layout69 records the earlier reachable1024x64 fatal, while
mode77 preserves logical geometry, drains reports and completes releases, then
recovers the same supported mode with fresh output. Parent authenticates six
frozen native sources, all four public Page/QMP mode observations, suspension
releases, recovered pixels, fresh populated app4, both real stopped barriers and
clean quit. The complete ARM Desktop suite,25 input regressions, all8 automatically
discovered layout controls and bare-kernel build pass. Actual640px title/file-row
rasters were inspected. Data: ignored target/parallel-arm-integration/shell-layout-review/.
This qualifies output/title/input/close recovery; media/video and full-case flags
remain false. App creation must explicitly fit its bounds before its factory.

Default-disabled native idle counters now observe actual executor selection,
publication, owner waits and the existing nonSMP legacy stall. Parent ARM checks
and an independent actual02 raw/process/pixel/protocol replay pass; enabled and
disabled kernels are authenticated separately. The active50µs busy-stall path
consumes much of each measured native window, with overlapping wall observations
and saturated host vCPU accounting. This motivates the continuing wait-handoff
design; it establishes neither exclusive CPU attribution nor a new scheduling
policy or per-view comparison. Commands, limits and raw anchors are in
tests/desktop-media/IDLE-DIAGNOSTIC.md; parent data remains ignored under
target/parallel-arm-integration/idle-counter-review/.

Public browser navigation, history and reload are now qualified in the finite
ARM nav84 gate, including actual painted edits after reload, secondary retirement
and resumed primary editing. Parent review authenticated the frozen sources,
response-specific HTTP/document/pixel observations, current retained/QMP proofs
and clean quit, and inspected the rendered glyphs. The matched old-binding85
control differs only in NativeBridge.cpp and fails the first navigation. ARM
oracle, HTTPS fixture, unchanged browser/audio route controls, all8 C++ objects
and bare-kernel checks pass. Reproduce with scripts/test-shell-navigation.py;
raw review remains under ignored
target/parallel-arm-integration/shell-navigation-review/. The rejection predicate
now reads the same captured serial prefix as its pixel proof. This does not
qualify primary close, broad editor support or reliable app lazy readiness.
