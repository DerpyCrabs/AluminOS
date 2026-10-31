# Derp integration (in progress)

ARM host tests on spark-3:

```sh
cargo +nightly-2026-10-26 test --manifest-path apps/derp/Cargo.toml --target-dir target/derp-tests -j4
python3 apps/derp/tests/proxy_test.py
python3 xtask/test_snapshot.py
```

The reference is `/home/crab/Projects/derp-media-server`, revision
`68ce81bb259105f78ce1196a9ef4b1320b3a982d` plus its existing worktree state.
Original files are untouched. Dedicated remote copy/build/state and retained
failed runs are under spark-3 `~/Projects/AluminOS-derp-7715dbfc/artifacts/derp/`.
`reference-provenance.json` records source and existing frontend asset digests;
the copied Cargo.toml alone adds `[workspace]` for isolated builds.

Red-green evidence: `history-red.log` then `lifecycle-green.log`; parent-found
loading-veto case `phase-red.log` then `lifecycle-green02.log`; seven typed
service tests in `service-green.log`. These run natively on ARM Linux, not in
the AluminOS guest. They do not establish native app/window integration.

Compatibility diagnostic (backend already running on its dedicated port):

```sh
ALUMINOS_DERP_ORIGIN=http://127.0.0.1:31983 \
ALUMINOS_ARM_BROWSER_CANDIDATE=osrasterinterface01@d9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c \
CARGO_BUILD_JOBS=4 cargo +nightly-2026-10-26 xtask run --target aarch64 --case browser-google --timeout 180
```

This opt-in test uses the real `/desktop` frontend and host backend through the
fixture TLS endpoint. It does not supply `window.derpDesktop`; the native bridge
and multiple browser views remain integration work. Do not count a successful
URL load as media support or native acceptance.

Current compatibility failures (retained, not acceptance):

- guest03: real `/desktop` HTTP200, native response parser rejects missing proxy
  framing; fixed proxy now emits length/chunk framing.
- guest05: main JS loads, module/font fan-out hits four-transport Capacity and
  app is blank. Production fixed-route admission now uses the existing finite
  queue, with eight-request real-TLS regression red then green.
- guest06: full module graph HTTP200 after fix, but rendered body remains blank.
  Runtime error/rejection diagnostics in the ignored frontend copy are pending.

Remaining required flows: native JS callable dispatch and ready/open events,
multiple app views and independent input/focus, async document flush on close,
reopen with retired-view rejection, server-scoped file copy/cut/paste, picker
selection/export/download, text save, image display, audio/video decode/output
and cross-window media focus. Registry policy tests establish none of the guest
flows by themselves. Audio's candidate native adapter is LibMedia Audio
PlaybackStream below AudioMixingSink; PCM driver work is a separate track.

Copied app compatibility overlay:

```sh
python3 apps/derp/build.py artifacts/derp/reference --bun artifacts/bun/bun-linux-aarch64/bun
```

The adapter checks the exact source preimage/postimage, archives the previous
frontend, applies `overlays/shared-worker-fallback.patch` with zero fuzz, runs
the two tests in fresh ARM Bun processes (module state is intentionally shared
within one runtime), then rebuilds the real EffectWeb frontend. Expected native
NotSupportedError uses the app's existing page-local SSE implementation and is
logged; unexpected constructor errors still propagate. Guest08 recorded the
actual native scheduler exception. Guest09 renders the expected desktop-client
required message at `/desktop`, with title `Library — Derp Media Server` and
real SSE response. This proves app startup after the overlay, not native bridge
installation. `worker-red03.log`, `worker-{unsupported,unexpected}-green.log`
and `frontend-build02.log` retain regression/build data on spark-3.

Parent reviewed the deterministic source overlay, pinned copy/build procedure,
ARM failure/success logs and actual guest09 capture before integrating. The
capture shows the real desktop-client-required page, so native integration is
still open. Coordinator review files are under
`target/parallel-arm-integration/derp-fallback-review/`. Reference tracked-file
hashes for EffectWeb and derp-media-server still match the coordinator's initial
baselines at this checkpoint.

The resolved-open overlay preserves legacy Qt `open(path,reader)` and optionally
uses `openResolved(Target)` in AluminOS. The copied Effect4 frontend POSTs to the
ordinary host `/api/desktop/resolve`, decodes metadata, then passes the owned
semantic Target to the native callable. Native Registry remains sole window
owner; no native command is encoded in a URL or HTTP request. ARM mapper tests
cover actual directory metadata without suffix guessing, legacy fallback and
invalid metadata rejection. `resolved-open-{red,green}.log` and
`frontend-resolved-build01.log` retain source regression/build results.

`run_compatibility.py` is an explicitly incomplete native acceptance diagnostic.
Its first run (`compatibility10`) recorded real Ctrl+L/End/Backspace/Enter and
accepted navigation to the host root, but the document stayed at `/desktop`
until timeout. That failure is retained; root-page/input acceptance remains open.


The root-page diagnostic (`run_compatibility.py … --root`) is separate from
native app acceptance. On spark-3, `compatibility-root13` retained the text
viewer timeout: the host fixture's single HTTP handler was held by SSE.
`proxy-stream-red.log` reproduces the concurrent configuration handshake timeout;
the fixed bounded 32-thread host fixture passes the two real TLS tests in
`proxy-stream-green.log`. Guest transport bounds remain unchanged. Normal
unmodified-output `compatibility-root14` then passed physical click/Enter, all
18 module responses, actual text response and rendered “Derp ARM acceptance
document” in arm-notes.txt (51.526 seconds). Raw captures and serial/QMP data:
`target/xtask/logs/run-1793402167381450696-754425/` on the dedicated remote;
driver logs/results are under `artifacts/derp/compatibility-root14*`.
This is host-served app input/rendering evidence, without native window bindings.

Lifecycle regressions also cover reopened closed-history ordering and rollback
of an unpublished native window only with explicit NeverStarted producer proof.
`history-reopen-red.log` and `no-producer-red.log` retain failures;
`no-producer-green02.log` records 13 ARM tests, including full desktop raster
restoration after no-producer rollback. Draining and Running cannot use rollback.

The native launcher verifier requires ready delivery for the exact new ViewId,
at least ten distinct successfully fetched module assets, retained app-body and
shell source/scanout matches, and no transport Capacity failure. It does not mark
launch successful on factory admission alone. ARM predicate regressions reject
view30 as proof for view3 and repeated downloads as a module graph; both fail
before the correction and pass afterward. Run
`python3 apps/derp/tests/native_oracle_test.py` (also in the host gate). Parent
results stay under ignored target/parallel-arm-integration/derp-native-launch-review/.
Actual app controls, close/reopen and media remain separate guest requirements.

`python3 apps/derp/prepare_media.py artifacts/derp/media` provisions deterministic
host-served text,320x180 quadrant PNG and4-second stereoS16@48kHz440Hz WAVE
inputs. It rejects differing existing data and symlinks before writing any file;
artifacts stay below checkout-root ignored directories. ARM waveform/PNG and
preservation tests: `python3 apps/derp/tests/media_test.py`; symlink mutation red
and2green retained as `artifacts/derp/media-fixtures-{red,green02}.log`.
`media-inputs.json` records payload hashes. These inputs are not guest persistent
storage, and their existence/resolution does not qualify native playback.

Copied app native window shortcuts now mirror Qt's Ctrl+W/Ctrl+N, with optional
Ctrl+Shift+T only when the typed reopen service exists. The capability-gated
helper leaves legacy Qt QShortcut ownership intact and uses the existing Effect
operation/error path. `build.py` consumes exact staged hashes and a zero-fuzz
shortcuts overlay, runs3 ARM Bun tests, then the real Vite build. Removed-W
mutation fails, restored helper passes; artifacts:
`native-shortcuts-{red,green02}.log`, `native-shortcuts-build02.log`.

`tests/native_interactions.py <recorded-browser-gpu-boot> <ignored-output>`
authenticates the recorded closed FAT entries, copies them, refreshes only the
normal generated prelaunch clock scalar, checks certificate dates and records
new image/clock manifests. It waits for actual rendered file rows before input;
the sparse body grid alone can precede asynchronous rows. Cold10 proves real
metadata POST/ready4/text GET/rendering (parent independently reviewed). Cold12
sends physical Ctrl+W through the actual native view4 and enters stop/drain, but
the factory did not report stopped within35seconds; repeated collection retained
the old text surface. The result explicitly keeps native_close/veto/reopen/media
false. Generic factory retirement remains shell-owned work. Failed04-12 data is
retained;04-06 additionally exposed replay clock/admission setup mistakes and11
an early file-row click. None is presented as a completed lifecycle gate.

Parent replay review corrected firmware VARS reuse: the harness now takes the
hash-verified pristine template from the original frozen source, not the
previous boot's writable VARS.fd. It records VARS.input.json beside the new
copy and rejects missing/changed/linked templates. The same correction applies
to the shared GPU/browser/shell replay helpers. Earlier cold captures remain
scoped observations; the full interaction gate must repeat with this input fix.

The copied native paste adapter now composes the typed clipboard snapshot with
ordinary host `/api/file-jobs` copy/move requests. This follows Qt's internal
host-library path in `desktop/qt/client.cpp`; external Linux clipboard imports
remain unsupported. It polls actual job status, keeps queued/conflict transfers
pending, surfaces failures/skips/cancellation, and clears cut only after a
matching successful completion. An in-flight transfer joins the existing Effect
close-flush handlers; failure vetoes that pending close. Legacy Qt paste remains
unchanged, and Ctrl+V can read another native window's clipboard selection.

`build.py` pins all overlay stages, including the file-tools keyboard guard,
archives the preceding assets and builds the real EffectWeb/effect4 frontend.
ARM5 transfer/flush tests and the Vite build pass in
`artifacts/derp/frontend-paste-build04.log`. Mutations ignoring job failure and
omitting close flush fail in `frontend-paste-{result,flush}-red01.log`; restored
results are retained in `frontend-paste-green03.log`. These are frontend contract
tests, not actual guest clipboard acceptance. Native cross-window transfer,
host Save/Edit, picker/export and drag/drop remain required guest gates.

Multiwindow completeness additionally requires at least four simultaneous copied
app views plus continued primary input and ordinary HTTP progress. The original
SharedWorker shares one feed across subscribed ports and closes it when idle;
its page-local fallback owns an EventSource per visible document. Four app feeds
can consume every native active HTTP slot. The host fixture's32-thread HOL fix
does not solve this guest admission risk; bounds stay unchanged pending actual
reproduction and a reviewed sharing/admission solution.

Fresh native launch-close13 exposed a missing integration constraint: generic
native methods have read-only descriptors. The first paste overlay assigned
bridge.paste, stopping the app fiber and leaving a blank native body despite
ready delivery. The failed guest/capture remains retained. The correction uses
a pure pasteDesktopFiles helper at all three existing paste call sites, with no
writes to the native object or global. Frozen-bridge ARM regressions reject the
old write; restored5tests and the real Vite build pass in
`frontend-paste-readonly-{red01,green06}.log` and `frontend-paste-build05.log`.
The helper returns the selected input count like Qt, including empty directories;
it still waits for the actual host job before completing. No generic binding
property was weakened. Actual clipboard transfer remains a separate guest gate.

The physical text/reopen gate additionally requires the known document glyph
region in both the first and reopened view. Its source records the independently
reviewed cold10 full-raster SHA and RGB region `(60,176)..(296,192)` for “Derp ARM
acceptance document”, excluding toolbar/caret. ARM replay positively matches
cold10 and rejects the retained actual Loading-editor15 scanout:
`artifacts/derp/text-content-replay-green01.json`. A ready callback, text HTTP200
or nonuniform toolbar cannot satisfy this content proof. Loading15/shortcuts-only16
and extra-Tab17 remain failed text-readiness diagnoses, with no close/reopen claim.

Normal-frontend native clipboard milestone: cold29-toolbar passed in17.672s on
Spark3 with the reviewed pure paste frontend,1CPU/8GiB and pristine firmware.
Physical Ctrl-selection/Ctrl+C in view3 copied Source into view4's CopyTarget;
Ctrl-selection/Ctrl+X there and the visible Paste button in view3 moved it to
MoveTarget. Typed observations show generations1(copy) and2(cut), matching native
completion after the two real host jobs. Payload SHA256 is
`f0aa23e427a211f0120ee384e4cdce9216ad209b6a3de5125e4725489135f133`;
original Source remains, copied source disappears after move, and a further Paste
button click creates no request. The final independently inspected scanout shows
MoveTarget/Source and keep.txt, with pending/error cleared. This does not qualify
Ctrl+V after directory navigation, failed-save close veto, four-app stream sharing,
text editor readiness without a diagnostic timer, picker/export, drag or media.

Replay the executable physical gate with a **fresh owned** library containing
Source/payload.txt (`Native clipboard ARM payload\n`), CopyTarget/keep.txt and
MoveTarget/keep.txt; configure those three editable folders in the copied host
backend. The fixture/data/frontend provenance used by the passing run stays in
`artifacts/derp/clipboard-backend03/` (port31986). Existing fixture runs are
preserved; the gate rejects reuse after copy/move. Example on the dedicated ARM
runner (the recorded browser-gpu image was built from mainf819 plus the bounded
clipboard observations):

```sh
python3 apps/derp/tests/native_interactions.py \
  target/xtask/logs/run-1793411078412693125-2411004/aarch64-browser-gpu-1793411108235559636-2411004 \
  artifacts/derp/native-clipboard-new --workflow clipboard --paste-mode toolbar \
  --origin http://127.0.0.1:31986 --library artifacts/derp/clipboard-backend-new/media
```

Raw passing data: `artifacts/derp/native-clipboard29-toolbar/`, including executed
harness, source/image/clock/pristine-VARS manifests, QMP/serial/HTTP, actual host
job states and final rasters. `transfer-evidence.json` authenticates those inputs
and payloads. Failures23-28 remain: cross-device modifier ordering, an oracle
confusing systemCtrl4 with browserCtrl2, navigation keyboard focus, and an early
focus assertion based on visually similar bodies. The corrected driver holds Ctrl
until native pointer admission, and verifies the real native hit-test window
before sending cross-window keys. Frame colors alone do not prove keyboard focus.

Four-app stream saturation is now reproduced in `native-multiwindow33/` rather
than inferred. Native views3/4/5/6 are admitted alongside the primary, but only
3/4/5 become ready. Four open SSE responses17/42/75/108 occupy the unchanged
four transports. The distinct Source-directory request124 is accepted into the
finite queue (total19→20), then gets no headers or host request for15.075s while
all four streams remain open. Primary native input still progresses. The same
host endpoint answers200/229bytes in24ms, excluding the earlier host-handler HOL
issue. This is an actual guest admission failure, not usable four-app acceptance.

The test-only/non-SMP HTTP observations log selected file/SSE admission IDs and
accepted totals without changing routing, bounds or engine code. The pure
`saturated_stream_queue` qualifier rejects early three-stream observations,
completed streams/requests, missing acceptance and reused app identities. ARM
seven controls pass; weakening saturation to three streams fails
(`sse-oracle-{red01,green02}.log`). `native-multiwindow33/admission-replay.json`
qualifies the raw trace; `evidence.sha256.json` authenticates its retained driver,
images, pristine firmware/clock, serial, HTTP and QMP. Earlier30/31 diagnoses are
retained with explicit nonqualifying sidecars. App-owned typed feed sharing is
next; no SharedWorker implementation or raised HTTP limit is claimed.

Parent replay authenticates the raw serial, HTTP, firmware input and result
against the evidence manifest; the admission source hash matches the frozen
guest. All seven ARM oracle controls pass. Review added an exact-path host
counterexample: any host response, including404/500, disproves the claimed
absence of a host request. The old qualifier fails this regression; the fixed
qualifier still identifies the actual blocked124 trace. Parent output stays in
ignored target/parallel-arm-integration/derp-sse-review/.

The app-owned `feed` policy shares one prospective host event producer among
bounded document channels. It admits at most16 channels and8 owned events per
recipient; publication rejects atomically if any recipient is full. Events carry
only the actual server's type and optional path/oldPath/newPath fields, bounded
at128/8192 bytes. Channel, subscription and producer lease IDs are distinct and
never reused. Windows still belong solely to the shared shell Registry.

`feed::requests` tracks at most64 native SSE request IDs. The pinned
`AluminOSBrowser/Requests/RequestClient.cpp` allocates nonzero, increasing IDs;
reconnects retain their lease, while a new lease requires native drain plus an
owner FIFO fence. Observer overflow quarantines ownership even after every known
request finishes. Only full stopped-view proof can clear that quarantine.
Unsubscribe requests stop; it does not establish transport completion. A close
veto performs no producer-stop transition.

ARM policy verification: `cargo +nightly-2026-10-26 test --manifest-path
apps/derp/Cargo.toml --target-dir target/derp-tests --test feed -j4` (14 pass).
Mailbox, lease, missing-stop-proof and ignored-observer-quarantine mutations all
fail; restored suite passes. Logs remain on spark-3 under
`artifacts/derp/feed-mutation-*-red01.log` and `feed-restored-green04.log`.
This checkpoint is policy only: profile observer installation, cancellation and
response completion, owned JS delivery and the four-usable-window guest gate
remain required. The fixed4-transport starvation in `native-multiwindow33` is
still the actual guest red baseline; no HTTP bound was increased.


The optional native feed consumer now installs the approved per-profile scalar
request observers and typed direct methods. A copied Effect frontend aggregates
subscriptions without changing native object properties. A real owner task is
admitted before it takes any Delivery; rejected queue admission leaves that
exact control/event in the mailbox. Full native stop revokes publication after
flush, retains the lease on veto, and hands off only after existing factory
stopped proof. Live unsubscribe waits Effect interruption/finalizers, then
native cancellation+response_finish, observed request completion and a FIFO task.

Mailbox Capacity remains explicit: rejected publication has no partial recipients,
then requests bounded native drain/reconnect and the original resync-required
invalidation alongside the next connected event. Native API failures never
select a per-window EventSource fallback. Request overflow stays quarantined
until full view retirement. The HTTP4-active/32-queued limits are unchanged.

ARM evidence on the assigned spark-3 tree: `feed-consumer-*-red01.log` records
actual production stop-revocation, premature native finish, bad event flags and
missing resync negative controls; restored owner/boundary/policy suites pass.
The pure frozen-bridge suite passes5 cases, actual copied-client native-first
selection1, real Effect stop/reconnect interruption2; omitting stopAndWait fails.
`feed-frontend-build02.log` records the real Vite build; `feed-kernel-check01.log`
records the integrated bare ARM check/all8 C++ objects. These are source/model
checks, not native transport-drain acceptance.

A new immutable66-file frontend is served by the separate owned backend31987,
`artifacts/derp/feed-backend01/`, with binary/assets/config/fixture provenance.
`native-feed-launch34/` passes the physical launcher with actual native view3,
15 distinct module assets, ready and retained/QMP body proof. Native subscribe,
one source start and connected delivery are observed. This one-view gate does
not qualify four usable views, leader handoff/veto or actual live source drain;
those guest gates remain in progress. Original31983/31986 servers and qualified
frontend snapshots are unchanged.

Parent review independently checks the17 new unsafe sites, affine delivery,
request ownership and native finish/fence contract. ARM policy/app and exported
boundary/owner tests pass; omitting observed finish or the resync invalidation
fails their corresponding regressions. A separate copied reference passes the
five frozen-bridge, two real Effect and one native-first client tests, then builds
the actual frontend. All8 C++ objects/bare-kernel compilation pass. Review data:
ignored target/parallel-arm-integration/derp-feed-review/.

Actual `native-feed-four36` renders Source/payload.txt and completes independent
physical directory navigation in each native view3–6, with one shared app SSE
beside the unchanged primary SSE. Parent matches eight frozen feed/native sources,
replays all four body/overlay captures and inspects the populated app. This is a
scoped four-view result: unsupported primary Reload still fails, and later
four38 retains a Loading readiness failure despite complete HTTP. Primary ordinary
progress and leader veto/close/live-drain gates remain open; no full multiwindow
or normal text-editor acceptance follows.

The parent independently authenticated the twelve frozen native sources and
replayed four40's source sharing, real transport/renderer/FIFO handoff and six
body/overlay captures. Primary success and the surviving Source directory were
visually inspected. Fourteen ARM oracle controls and the two physical-probe
fixture contracts pass. Parent controls additionally reject a wrong old lease
and a third SSE during retirement; both were admitted by the former checker.
Raw parent review: ignored target/parallel-arm-integration/derp-feed-four-review/.

`native_interactions.py --workflow feed --primary-content-probe` now exercises
four native apps plus ordinary primary-browser input/HTTP, and title-X source
handoff. This finite fixture is1024×768 with720px list-layout app content; it is
not a responsive-card or mode-change oracle. It authenticates the exact named
primary-content fixture in served HTML before boot, then requires native focus/
hit-test, a real response describing CopyTarget/keep.txt(size12, text, non-dir),
green scanout pixels and independent retained body/overlay matches. The primary
keeps its original page-local SSE; the four apps share one additional source.

Run40 passes22.043s: views3/4/5/6 each physically navigate to Source and render
payload.txt; primary Window3 fetches and visibly completes; title-X closes
leader3, then view4 starts lease10/transport156 and renders the survivor. Raw
`artifacts/derp/native-feed-four40/` includes QMP/HTTP/serial, image/clock/pristine
firmware, executed driver, ordered-handoff replay and evidence.sha256.json.
Independent inspection of `feed-primary-content-001.ppm` and
`feed-survivor-000.ppm` confirms the actual success button and29-byte file list.
The strict oracle requires both old transport finish and renderer collection
AFTER cancel and BEFORE FIFO/native removal/new producer; those two completions
may arrive in either order. Twelve ARM oracle controls pass; duplicate-source
mutation fails. The old primary fixture's mere text-hint check fails the new
metadata controls, and the corrected two fixture tests pass23 assertions.

Backend03 on31989 has the same production JS/CSS as backend01/31987 and an
explicit test-only index HTML delta(SHA256
5764adfa8a1f0d3f74b82c65ca992fd521acf54b5765e573350a5157cb9ac3f9).
It serves66 files:65 are identical; the index differs for ALL views even though
its capability guard takes no branch in native app documents. Provenance retains
both HTML hashes, fixture, config, binary and every asset hash. No timer, engine
change, native RPC or shell-navigation implementation is part of this probe.

Failures remain:35 wrongly counted the unchanged primary stream;36 hit the
explicitly unsupported shell Reload;37 Ctrl+W produced completed native keys
but no stop;39 never sent X because a driver assumed one proof rectangle rather
than a resize-corner split.38 and41 are genuine app6 Loading timeouts despite
ready and successful API/module responses; their frames are retained. The newer
driver also requires a NEW ordinary directory request/render after handoff;
41 timed out before that stage. Run40 does not establish that stronger step,
reliable readiness, live unsubscribe drain, real failed-save veto, normal editor,
Ctrl+W, picker/export or media completeness. The frozen image predates e69's
reviewed input correction. These limitations remain work, not passing claims.

The concrete Open task now fits its computed native frame to the shared usable
area BEFORE Windows.open and producer dimension extraction. ARM production-owner
regression fails on the old y16 frame above the40px panel, then passes with the
fit. It also checks640px child geometry(16,56,608,408)/factory608×372 and a64px
unsupported output: no factory/window/history or view-ID consumption occurs on
failed fit. Native startup rollback/reopen/history and feed tests stay in the
same executable harness. Logs: `open-fit-{red01,green01}.log`. This is model
geometry evidence; a new affected guest/mode check remains required.

The parent subsequently passes that affected ARM/KVM gate on main9ee9eec plus
this fit change: all four Page/QMP modes,1024×64 suspension and same-size recovery,
plain unmodified editing, Library3 close, freshly fitted populated app4 at
(16,56,608,408)/608×372, its physical close and clean quit. Eleven frozen source
hashes match the staged implementation and tests; actual recovered/fresh rasters
were inspected. The unchanged77-input candidate, normalv6 object,1CPU8GiB profile
and pristine VARS are retained. Frozen parent invocation on Spark1:
`/home/crab/Projects/AluminOS-parent-idle-review/target/xtask/logs/run-1793424722725121172-1125339/`.
Raw `artifacts/parent-fit/guest01/`; local review remains ignored under
target/parallel-arm-integration/derp-fit-review/. The bootstrap deliberately
reports full-case unverified; the finite layout/input/close gate passes without
granting PCM, video or full app-lifecycle acceptance. Initial lock/cache/DNS setup
failures remain retained; no personal service or original library was changed.

Native close callback rejection now includes at most8192 emitted UTF-8 bytes
from the pinned `Value::to_string_without_side_effects()` formatter. No extra JS
coercion is added, and status6/veto behavior stays unchanged. The emitted-byte
limit does not bound the formatter's temporary allocation. ARM actual old-image43 reaches
request-status6 but loses the diagnostic detail. Image44 compiles all8 C++
objects/kernel and native app launch; actual45 exposes the scalar exception and
keeps both view4 and producer3 live after diagnostic veto. This is a synchronous
diagnostic callback rejection, not host failed-save parity.

Raw `artifacts/derp/scheduler-close45-green/` records23.134s, actual text glyphs
before snapshot, view4's9 lazy/import/map phases and producer3's27 scheduler
phases(3 zero-delay admits/fires, none pending). The copied03 frontend has finite
phase writes and replaces the EXISTING close callback with a snapshot/throw; no
observer, timer, interval or explicit microtask drain is added. These are healthy
DIAGNOSTIC traces, not a normal-frontend fix or proof of the stalled cause.
Old43 and unsuccessful inline-registration42 remain retained. Corrected driver47
passes23.734s with actual editor glyphs, real title-X veto on both views, continued
root rendering and the SAME producer3/channel1/lease3/transport49; primary17 and
app49 remain open with no native finish/stop/retirement. Offline replay of45 and47
passes the same explicit live-veto predicate. This is not an async flush test.
Four46 retains its driver NameError after snapshot; it is not a passing workflow.

`diagnostic_scheduler.py` now builds this finite investigation copy from pinned
preimages, guards every write against cache symlink escape, runs the scalar
snapshot/parser regressions, then builds real Vite output with asset/compiler
input provenance. It adds no timer, observer, promise continuation or checkpoint.
It DOES wrap existing scheduler callbacks to mark firing, changes code shape and
replaces the existing close flush callback with snapshot/throw. These timing and
behavior differences forbid treating a healthy trace as normal-app acceptance.
The4096-row buffer retains only scalar phase/ID/count values; snapshot reading
never registers work or writes DOM/native objects. Trace overflow or more than32
pending IDs poisons the snapshot; truncated/oversized JSON cannot establish
absence of pending work. JSON cannot override the native logged view identity.

Reproduce on the dedicated ARM tree (each output must be NEW):

```sh
python3 apps/derp/diagnostic_scheduler.py artifacts/derp/feed-build01/reference artifacts/derp/scheduler-diagnostic-new --bun artifacts/bun/bun-linux-aarch64/bun
python3 apps/derp/tests/scheduler_inputs.py artifacts/derp/feed-build01/reference artifacts/derp/scheduler-inputs-new
python3 apps/derp/tests/scheduler_oracle_test.py
artifacts/bun/bun-linux-aarch64/bun test ./apps/derp/tests/scheduler-snapshot.test.ts
```

Actual44 frozen image (before the later Open-fit change) plus immutable03 frontend
on owned31991 is replayed by `native_interactions.py --workflow scheduler`;47
also waits native focus completion before content input. Raw paths are under
`artifacts/derp/scheduler-{close43-red,close45-green,close47-green,four46}/`.
The parser has5 ARM tests; the snapshot has3 tests/10 assertions. Retained
`schema-red01` and `pending-red01` reject the previously accepted view override
and incomplete pending IDs; restored checks pass. `parser-limit-red01` retains
the removed-byte-limit mutation, and `inputs-mutation-red01` proves that removing
the ownership guard modifies the separately owned fake reference. Restored
input rejection preserves exact pinned bytes. Corrected four48 passes29.875s after the46 driver import failure, while still
explicitly leaving four-usable acceptance false. Real builder06 and the current
removed-limit/restored-five-controls mutation pass. Actual
stalled lazy state, timer causality and a production scheduling fix remain open.

Parent review independently passes the copied-input guard, real ARM Vite build,
all8 C++/bare-kernel build,3 snapshot fixture contracts and6 parser/lifetime
controls. Two added negative controls reject duplicate JSON fields hiding
overflow and payloads whose JSON alone fits8192 bytes but whose emitted snapshot
prefix exceeds the logger's complete detail bound. Both diagnostic45/47 manifests,
twelve frozen native sources and the current logger source are authenticated;
the stricter decoder still qualifies their live producer/transport veto. Actual47
editor glyphs and Library/body/overlay rasters were replayed and inspected.
Review data: ignored target/parallel-arm-integration/scheduler-diagnostic-review/.
The pure parser controls are registered in the standard host suite. No normal
production frontend or browser scheduling policy is changed by this package.
