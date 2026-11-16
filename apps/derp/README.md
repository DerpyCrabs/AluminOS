# Current upstream overlay baseline

The compatibility copy now starts at the revision in `overlays/manifest.json`.
Create a fresh dedicated source copy at that revision before running `build.py`;
old staged copies are rejected rather than fuzzily upgraded. The manifest pins
all stage preimages/postimages, patch bytes and installed helpers. Application
is idempotent and modifies only that dedicated copy.

Four overlays remain: resolved native opens, native shortcuts, native clipboard
paste, and the native shared admin feed. SharedWorker fallback and connected
explorer focus are upstream; the read-only paste correction is folded into the
paste overlay. `overlay.py` validates inputs before applying any changes.

The records below describe historical integration runs on earlier baselines;
they are not acceptance evidence for this rebase. For this rebase, the overlay guard tests (3), native adapter and upstream
regression tests (43), and production frontend build passed on spark-3 ARM in
`artifacts/derp/upstream-review-748eaf8` of the dedicated remote checkout.
Fresh full-system validation on both architectures is still required.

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

A narrower copied diagnostic supports `--preserve-timer-callbacks`: it marks the
existing Dispatcher callback body while passing the ORIGINAL function to the
original timer. The ARM VM regression rejects the wrapped variant, then checks
exact callback identity and the real Dispatcher drain/resume sequence. Timer
admit/fire/cancel hooks are deliberately absent, and snapshot metadata says
`timerCallbacksObserved:false`; empty timer IDs then do not prove timer inactivity.
`--lazy-only` additionally leaves pinned Scheduler.js byte-identical and marks
only the actual lazy/import/map/observer path. Both remain copied diagnostics.

Actual49(original identity) and51(lazy-only) are healthy text+diagnostic-veto runs;
50 captures a healthy fourth-root diagnostic with the explicit unobserved flag.
51 reaches9 actual lazy/import/map phases with Scheduler.js SHA256 cb25642a…
unchanged. This rules out treating the wrapper alone as a demonstrated cause,
not intermittent failure or instrumentation timing. Builders09/10 and6 parser,
4 scalar snapshot and1 callback-identity ARM tests pass; wrapper identity red02
is retained. No normal frontend or native scheduler change follows.

Separately, NORMAL52 uses immutable SHORTCUTS02 on31983 and image44: actual glyphs,
Ctrl+W/renderer join/FIFO/native close4, SAME AppId3 reopened as fresh ViewId5,
glyphs again/reclose/live shell input all pass18.637s. Both captures were inspected.
The66 on-disk frontend files match the qualified snapshot; the ordinary server
replaces INITIAL_DATA with entries[] in served HTML, whose exact bytes/hash are
retained. This is read-only document rendering through the original CodeMirror component;
contenteditable input/save, failed-save veto and reliable lazy readiness remain
unproved. Genuine normal16 Loading and later
root-loading contradictions remain preserved. The generated16-vs52 comparison
records changed native sources, identical recorded compiler/feature flags and
candidate/profile, same named frontend requests, and the missing historical
all66-file hash manifest. It does not isolate a mechanism or accept a fix.
Raw data: `artifacts/derp/native-text52-normal/`, including offline-replay.json,
normal-negative-comparison.json, clock/pristine VARS, sources and image manifest.

The physical `native_interactions.py --workflow edit --library <owned-media>`
gate admits only a fresh regular arm-notes.txt fixture. It waits actual initial
glyphs/body before typing, sends native content input/Ctrl+S, then requires exact
changed host bytes plus the genuine `/api/files/edit`200 and retained/QMP output.
`editor_inputs.py <new-artifacts-output>` rejects stale or symlink fixtures BEFORE
VM provisioning; actual ARM missing-guard mutation fails and restoration passes.
No edit acceptance exists yet. On separate31995, normal SHORTCUTS02 plus an
allowlist limited to the copied file,53 and55 both remain Loading with all text/
module responses200;55 retains70s readiness, including real SSE deadline finishes.
No typing/save was sent and the file stayed unchanged. Matched copied lazy-only54
loads successfully, so it remains a timing-confounded diagnostic, not a fix.
Raw `artifacts/derp/native-edit{53,55}/` and `scheduler-edit54-lazy/` preserve both
sides. Original31983 files/backend and reference sources remain unchanged.

`diagnostic_keys.py` creates a NEW pinned copied frontend and marks the EXISTING
Window capture listener before its guards. No new listener, timer, focus or
clipboard call is added. Sixteen bounded scalar rows retain key/modifiers,
target name/connection and defaultPrevented; the existing close callback snapshots
those rows and public activeElement, then deliberately vetoes. No Event/DOM node
or native property is retained or rewritten. This is a diagnostic frontend.
Three ARM helper contracts include actual patched-listener admission/disposal
and frozen native methods; removing the mark fails, restoration passes. Two
strict parser controls reject truncated/oversized/duplicate/overflow evidence;
the real Vite builder includes them and pins the untouched scheduler/lazy/paste/
explorer inputs. Run it with a new artifacts output and the accepted pure-paste
source copy; `native_interactions.py --workflow keys --library <owned-media>`
exercises the physical boundary with immutable58 inputs.

Normal56 receives Ctrl+V in native Window24 but makes no native clipboard read.
Actual copied diagnostic58 confirms WHY no Window shortcut can fix that event:
view4's existing Window listener records ZERO keys, while activeElement is a
DETACHED TR. The source3 positive control records Ctrl+C from a connected TR;
both views remain live after native title-X diagnostic veto. Native V adoption
and actual completion are separately required.57's earlier library4 Loading
failure is retained and supports no key-boundary conclusion. Raw
`artifacts/derp/native-key58/` contains key-traces.json, native/HTTP/QMP, pristine
firmware, clock/image and twelve-source evidence manifest. This identifies the
app document focus loss; it does not repair ordinary browser/engine focus rules.

The pinned copied explorer focus fix now consumes the existing navigation focus
request even when public activeElement is a detached old row. It uses the SAME
requestAnimationFrame callback and public connected-row/container focus. Live
connected focus and dialogs/menus are preserved; disposed/disconnected bindings
cannot perform this focus-on-load handoff. No engine focus rule, native session,
Window listener, bridge method or timer is changed. the historical explorer-focus adapter
requires the exact94c299… preimage or6a6137… postimage in an owned artifacts copy;
`build.py` consumes the reviewable patch and registers the actual-function test.
ARM old-source tests fail2, then all4 pass(16 assertions), including connected
editors/rows, dialog, detached binding and late-disposal protections. Existing
frozen-bridge paste5/28 assertions and shortcuts3 plus the full current native
feed frontend suite/Vite build pass.

Normal59 first proves Ctrl+V/native generation1/real host copy. The next Cut
fails because the original shortcut opens File operations: its retained capture
shows a blurred modal, so the old broad body predicate accepted a blocked list.
The driver now physically dismisses that dialog, requires the unblurred Source
folder icon at the finite720px-list fixture position, and waits native focus ACK
BEFORE sending content pointers after a task click. Both always-false/always-true
listing-matcher mutations fail; all15 ARM oracle controls pass after restoration.

Normal60(pure-paste05+ONLY focus patch) and61(current native-feed frontend+ONLY
focus patch) pass21.892/21.896s: physical Ctrl+C/Ctrl+V copies Source to CopyTarget,
Ctrl+X/Ctrl+V moves that copy to MoveTarget, generation1/2 native completion is
accepted, two ACTUAL backend jobs are completed without errors, moved payload
hash is f0aa23e4… and the original29 bytes remain intact. Copied Source is gone,
cut completion clears the exact native generation, and a subsequent paste adds
no host job. Actual copied/moved unblurred Source rows and independent retained/
overlay/QMP matches are preserved. This does not qualify reliable app readiness,
real in-flight failed-transfer veto, live feed unsubscribe, IME, picker/export
or media.56 and57 negatives and59 partial/modal failure remain retained.

Assigned Spark3 paths: `artifacts/derp/native-clipboard60-focus/` and
`native-clipboard61-feed-focus/` include exact executed harness/helpers, raw
native/QMP/HTTP, pristine firmware/clock-only FAT, twelve frozen native hashes,
actual-host-jobs.json and final host files.61's manifest SHA256 is
298886610fbc3e1cfc8a22d8511d3bac7b3b76027804cf9350f9f22f82d41d19.
New owned backend32001 serves the default native-feed+focus build; original and
prior services remain intact. Image44 predates later native fit/navigation; no
new engine/candidate/decoder source was built for these frontend gates.

Freeze checkpoint: PNG associations62/63/64 are terminal. Actual64(current native
feed+focus frontend, original frozen44/d931 image) passes20.752s: known four PNG
quadrants, real keyboard rotation, raw `/api/media/arm-colors.png`200 and320×180
output, close4, SAME AppId3/fresh ViewId5 reopen, reclose5 and continued shell
popup. Full original-size and rotated rasters were inspected. The two portable
ARM image-oracle controls reject thumbnail-only, wrong orientation/region,
uniform and malformed output. No image edit/export, audio/video or full media
acceptance follows. Data: `artifacts/derp/native-image64-reopen/`, manifest
86abd1185f6c50db2ba80554321558c2e510c153891d10a263b43776f71837fd.
The earlier62/63 finite viewing/control/close results and all older failures are
preserved. No engine/archive/CPU-video candidate changes were consumed.

UNQUALIFIED asynchronous-veto checkpoint at the requested scope freeze: fresh
source65 compiled all eight C++ objects, linked the ARM kernel and rendered the
root app (58.997s); its new close-begin/finish scalar logs were not exercised by
an actual close. `ready=true` records stop-queue admission, never quiescence.
`native-veto66` failed at CopyTarget navigation (51.144s), before any host job,
held response or close/veto. The cut selection remained active; the retained
harness correction now waits native Ctrl-release ACK, clears JS selection with
Escape and waits its release ACK before navigation. It has NOT been rerun.
The host-only bounded transfer gate's two transport controls pass, including
same-job repeated-poll withholding; actual failed-transfer/veto/lease behavior
remains unqualified. Source66 and all failed data are retained, manifest
fe3730158ce73ae9c468ca93f0e8aa80b1f1dc41390a7a326fc8b1c8279cf888.

Owned Spark3 cleanup is recorded in
`artifacts/derp/freeze-2026-10-31/cleanup.json`: twenty owned backends stopped,
zero remaining; no owned guest/proxy/HTTPS fixture remains. Failed runs, backend
state and source caches remain on disk. The later explicit x86 parity request
reopens only native app/binding/window/clipboard/feed work; no further async-veto
experiments or CPU-video candidate changes are included.

Bounded x86 parity continuation: `run_native.py --target x86_64` and cold
`tests/native_interactions.py --target x86_64` retain the same real app/service
workflow. The target pairs x86 TCG/q35/BOOTX64 with its committed contract and
fresh frozen OVMF VARS pin; ARM retains KVM/virt/BOOTAA64 and the existing d931
candidate. Inherited ARM candidate selection is removed from x86 launch. Four
portable admission controls pass, including the actual launcher against fixture
Cargo (no guest), wrong-target/accelerator rejection and unchanged/missing/linked
firmware checks. The actual old ARM-only launcher fails the x86 forwarding
regression. Local x86 native Rust policy/feed and exported-boundary/production
owner suites pass; these host checks do not establish x86 guest app parity.
Logs remain under `target/derp-x86-parity/`; actual x86 guest launch, window,
clipboard and shared-feed acceptance are still pending the generic embedding
and authenticated closure build.

The original x86 closure was copied read-only into `artifacts/x86-closure/`:
all76 archives, allocator bridge and resources match the existing freezer's78
hashes. Explicit `browser-inputs.py --entry-root ... --bridge-object ...` passes
in `artifacts/x86-frozen-original01/`, manifest656d7c42… with77 link entries.
For the actual root-reviewed launch selection use the paired absolute settings
`ALUMINOS_X86_CXX_ENTRY_ROOT` and `ALUMINOS_X86_CXX_BRIDGE_OBJECT`; no ARM candidate
key or unaccepted CPU-video candidate belongs in this lane. Fresh host backends
32010(media),32011(clipboard),32012(feed) are staged with authenticated normal
native-feed+connected-focus assets and separate writable state. Media/clipboard
match all66 frontend files; only feed's HTML appends the named finite primary
HTTP probe. No guest or host fixture has been started from these staged inputs.

The ordinary launch gate also clears inherited x86 trial-candidate selection.
Its actual-process regression fails against the preceding helper when an ambient
unaccepted x86 candidate reaches fixture Cargo, then passes after correction.
ARM still selects its existing d931 input; x86 uses the original frozen closure.
No CPU-video candidate is implicitly admitted by the new target option.
The matching ambient `ALUMINOS_X86_TRIAL_STORE` is cleared as well: the root
selector rejects orphan trial-store settings. Its actual-launcher mutation is
red before clearing and all four controls pass afterward. The explicit original
closure directory/bridge pair remains forwarded unchanged.

First bounded x86 native-app attempt02 is terminal (source1ff7869 atop reviewed
f4d8b8f/8838030, original76-archive closure, TCG1CPU8GiB, current normal OL shell
bundle and unchanged66 native-feed+focus app assets). The existing launch helper
returns its finite ready/root-delivery/render predicate true after101.847s,
including26.05s kernel build; view3/app2,15 distinct assets, root files200 and
native SSE200 are present. Independent final QMP013 was inspected: toolbar/Home
and Loading/empty content, NOT a usable populated library. This does NOT accept
x86 app workflows, clipboard, feed progress, close/reopen or media. The helper
stops at the first matching nonuniform frame; file completion occurs near stop.
No cause is inferred from that finite sample or from the separately reported
shared URL-factory dummy-document bug. No extra guest or app workaround follows
while the shell/root factory fix is pending.

Raw source/build/firmware/closure/QMP/HTTP/captures remain in own Spark3 x86 lane:
`artifacts/native-x86-launch02/` and
`target/xtask/logs/run-1793436993888722784-2909042/x86_64-browser-gpu-1793437022284639265-2909042/`.
The evidence manifest SHA is11c39b2f53a18d62a3935cf42295dfdb7c8ba46205bf22991ba0159991ad59c8.
Only owned production backend PID2900713 was stopped after validating its exact
executable/cwd; cleanup records zero remaining owned QEMU processes. The existing
launch helper used its process-group termination path, not a native lifecycle
or orderly-close acceptance. Earlier pre-VM setup failures (missing Cargo PATH,
missing production flag) remain retained. Local inspected capture is
`target/derp-x86-parity/launch02/final.png`.

The next affected functional gate now waits for the actual root-files200 and
visible cyan/blue file-row pixels in the finite720px explorer icon column before
sending content input or accepting launch. Existing per-view body, overlay,
ready and unique-asset checks remain required. `library_content_ready` is explicit
in the launch result. Eighteen oracle controls pass; both always-false and
always-true mutations fail. Actual x86launch02 and earlier ARM64 early empty
frames reject; the authenticated populated x86launch03 row accepts. The two small
named crops are executable fixtures, with full source hashes documented beside
them. This is a host acceptance wait, with no app/frontend/native-service change.

Cold x86PNG04 is a retained host-portability negative:80.345s, before any app
input. Its old initial wait required the ARM-only `readyState` diagnostic even
though the preserved x86 entry intentionally has no such export. Actual04 has
zero readyState observations, a valid current shell-overlay match, desktop200
and164 primary-content ROI colors. Offline replay reproduces that exact mismatch.
The x86 initial wait now uses the same independent primary pixels and HTTP as
the working launch helper plus overlay equality; ARM retains its original entry
observation. Application readiness still requires actual file rows and body/
overlay proofs. Five platform and18 oracle controls pass, and the old ARM-only
status assumption fails its new regression. No timeout, kernel, native binding,
frontend or frozen image change is involved. Data remains in
`artifacts/native-x86-image04/`; this is not an app or window-lifecycle failure.

The root-row ROI now starts at y236, excluding virtual Favorites/Most Played.
A virtual-row-only frame was a real verifier red; the corrected18 controls and
actual03 populated/02 Loading fixture crops pass. This is a stricter host oracle,
not another guest run or app change. Source raw PNG05 and its executed old helper
remain unchanged; its later actual image/input/stop/reopen proofs are independent.

X86 clipboard06 is a retained read-only fixture negative (154.258s). Native
copy admission succeeds for view3/generation1, Ctrl+V reaches/adopts/completes in
view4, but native clipboard-read never runs, no host job exists and no copy is
created. The before/after captures both show the actual empty CopyTarget with
focused listing. Closest original `file-tools-controller.ts::paste` returns
immediately when `isPathEditable` is false; our served config incorrectly had
`editableFolders: []`. Qualified ARM61 explicitly permits Source, CopyTarget,
MoveTarget. The old backend/config/data stay intact; a fresh owned backend02
(port32013) now uses exactly those three permissions. No app, binding, focus or
engine change is involved. The host clipboard helper now rejects the read-only
fixture before any guest input;19 oracle controls pass. Every normal new library
also waits for actual file rows before content pointers. Clipboard parity is
still open until the affected retry completes.

## User-requested terminal checkpoint

Development is paused at the explicit scope stop. Root owns final local native
GUI startup; no worker local desktop VM was launched.

Qualified finite x86 results on the original closure, normal assets and actual
app: launch03 populated rows (104.449s including26.10s build); PNG05 physical
open/rotation/raw320×180, real close4 with cancel/collection/FIFO, sameAppId3 +
freshViewId5 reopen/reclose and continued shell popup (135.812s, QMPquit0).
Original-size, rotated and reopened scanouts were inspected. No media-wide or
reliable-readiness claim follows from this finite image flow.

Clipboard06 remains a read-only-fixture negative. Corrected clipboard07 fails
its stronger second-library wait at109.091s: view4 ready, root files200, toolbar
and Loading, no actual rows, native clipboard read or host job. No further
clipboard/feed guest, timer workaround, TS/native fix or green hunting follows.
Actual x86 clipboard transfer and four-usable-app/shared-feed/primary progress
remain UNQUALIFIED; earlier x86 host policy/feed/boundary checks remain host-only.
The genuine in-flight failed-transfer veto and live feed unsubscribe remain open,
as do writable editor/IME, picker/export/drag and full app audio/video obligations.

Reproduction entry points from the dedicated Spark3 lane:
`python3 -B apps/derp/run_native.py artifacts/NEW --target x86_64 --origin http://127.0.0.1:32010 --timeout 180`
uses the explicit original closure pair, authenticated SDK and current shell
assets described above. Accepted PNG replay:
`python3 -B apps/derp/tests/native_interactions.py BOOT03 artifacts/NEW --target x86_64 --workflow image --origin http://127.0.0.1:32010`.
No command is running at handback. BOOT03 is the exact retained launch03 path
above; all writable firmware comes from its pinned frozen pristine template.

Own remote root `/home/crab/Projects/AluminOS-derp-7715dbfc-x86` retains complete
raw output. Manifest SHA256s: launch03 full244 receipts
46b6281891d9dc4f2b4240f4bb1b06a8c3313a24c4e05c4b04c837d3ec61b73c;
PNG05 586 receipts3291c73886ea8abc7700b41c37ac9de68b7897bcb4e6d64f0b07365ad3e91a1b;
clipboard06 677 receipts01067694f6fdf62676a297074ece59c5762490eb557368af925e4003b84397e1;
clipboard07 464 receipts3b2a4cccedfdae275d1ed95568878210e5848126e126a0108603125e88f2819a.
All old loading, private-status, read-only and async66 failures remain preserved.
`artifacts/final-user-pause-cleanup.json` records zero owned guests/backends/
fixtures; only exact owned processes were stopped. Local inspected PNGs and
portable test/mutation logs remain ignored under `target/derp-x86-parity/`.
Latest host checks:5 target/fixture-forwarding controls,19 native oracle controls,
virtual-row/readonly/ARM-status mutation reds and bootstrap source policy green.

Current compiled clipboard compatibility is tracked in [CLIPBOARD-ABI.md](CLIPBOARD-ABI.md).
The frozen Memory05 bundle lacks the snapshot adapter; source-only tests do not
qualify it. A fresh owned build passes static ABI controls, with no new guest claim.
