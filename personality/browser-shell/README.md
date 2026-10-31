# UI-only Ladybird embedding (in progress)

ShellView is a separate PageClient fork of the first-party derivative14 adapter.
It shares the existing main-thread VM and immutable engine libraries; it does not
initialize another VM, change NativeView, or patch ordinary browser windows.

`ShellView::InstallBindings` receives the new document's Realm, global object and
view ID before parsing scripts. Apps install their own named objects using
`install_bindings` and a static Method table. Native callbacks capture only view
ID and a function pointer; no untraced JS pointers or borrowed spans survive.
Callbacks validate live view identity in their native service before work. This
is a direct native call within the same process/address space/privilege level.

The owner roots each ShellView through close and retirement. `close` stops
publication, snapshots the view's owned Fetch controllers and native request IDs,
cancels/completes those requests through the existing native bridge, stops the
controllers and destroys the traversable. Normal completion runs ResourceLoader's
active-request cleanup. This UI-only teardown fills the pinned Document::abort
Fetch-cancellation FIXME without changing ordinary NativeView or engine archives.
It does not grant producer-stopped proof. `collect_retired` waits for Navigable
GC/renderer join, then an owner FIFO
callback barrier establishes `stopped(view)`. Only then may native Registry and
surface ownership be revoked. `forget_stopped` releases that proof afterward.
The collection runs only after the outer engine pump returns, outside JS/native
borrows and masks. Weak-pointer probes return before the next collection; no
stack clearing, root exemptions or forced cell destruction is used. See ADR0128.

`open_url` accepts bounded HTTPS UTF-8 and a component-lifetime installer/profile.
It validates before producer creation, consumes instantiated identities even on
failure, and uses ordinary Page.load. SessionStorage remains per-view. All calls
run on the engine owner outside State/Desktop borrows and native masks.

The snapshot now uses shared Registry/Desktop bottom-to-top order, live native
bounds/roles/closing state and real document title, URL and history flags. App
close is an owned task invoking the app-specific callback in its actual realm;
native removal still requires engine stopped proof after the async flush/stop
protocol.

Scoped Spark2 ARM/KVM gate: `artifacts/shell/scoped-close01` in the dedicated
`/home/crab/Projects/AluminOS-shell-ec5c1a1b` tree. The pristine pinned firmware
input is recorded in `VARS.input.json`. Real file rows render in view3; physical
native X reaches GC/renderer join/FIFO/native close; primary Tab and shell popup
continue; fresh view4 renders real rows and closes through the same proof. The
image is frozen under `target/xtask/logs/run-1793408985809508148-937372`.
The cancellation-only mutation under `target/fetch-cancel-negative38` fails in
`artifacts/shell/cancel-negative01`: populated view3 remains in drain without
collected/barrier/closed. Its frozen source differs from pristine37 only in the
two removed native request-cancel/response-finish calls in ShellView.cpp.
Earlier phase30/31/34 failures and graph diagnostics remain ignored artifacts.
Run the executable gate against a newly frozen image (300-second clock admission):

```
ALUMINOS_DERP_ORIGIN=http://127.0.0.1:31984 \
python3 scripts/test-shell.py <fresh-boot-evidence> artifacts/shell/<new-run> --application
python3 scripts/test-shell-oracle.py
```

Full acceptance remains open beyond the accepted textarea/desktop CtrlL,
scoped navigation/history/reload and display-mode paths. Contenteditable,
primary close, app veto/reopen and complete media workflows remain separate;
primary close still explicitly rejects.

Compile in the dedicated runner tree (generated output stays ignored):

```
LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-closure15-normal01/work/host/usr/lib/aarch64-linux-gnu \
python3 personality/browser-shell/compile.py \
 /home/crab/Projects/AluminOS-closure15-normal01/work/build/aarch64-browser/compile_commands.json \
 target/shell-embedding
```

Output-mode negotiation now queues every live, non-closing Registry producer
outside the native State borrow. Unchanged extents are reissued when a later mode
supersedes a pending negotiation; pending keys/focus survive. UI ViewResize Busy12
retains the exact command; other resize errors and legacy primary resize remain
strict. `Shell viewport view=N width=W height=H` reads public Page::window_size()
after acceptance, including initialization/unchanged sizes. Backing allocation
is independent and may remain padded.

Mode-only ARM checkpoint: dedicated Spark2 `artifacts/shell/mode-only57`, frozen
image under `target/mode53/index-source/target/xtask/logs/` invocation
`run-1793414862614584635-2018128`, boot
`aarch64-browser-desktop-media-1793414892400083872-2018128`. All8 additive C++
objects and Rust kernel compiled from the staged mode-only source. The actual
native Library view3 remained live through800x600,1280x720,640x480,1024x768;
public Page viewport640x444 at640x480 matched native content geometry, latest
retained-body proof and fresh shell/QMP pixels. Fresh pinned firmware and copied
clock-only FAT were authenticated. QMP quit acknowledged, exit0. Existing panel
occlusion/bounds policy is preserved. This is display-mode acceptance only.

Reproduce on the dedicated ARM runner with the recorded image and ignored
executed helper/oracle in `target/mode56/`:

```
python3 target/mode56/run_modes_only.py <mode-only57-boot> artifacts/shell/<new-run>
cargo +nightly-2026-10-26 test -p aluminos-desktop --test lifecycle
cargo +nightly-2026-10-26 test --manifest-path tests/browser-input/Cargo.toml
```

Nine lifecycle and22 mode-only input tests pass. Missing-second-producer and
queue-truncation mutations fail; old strict Busy handling also fails its new
retry test. Raw reds/greens remain `artifacts/shell/mode53-*` and
`mode-only57-*`. Preliminary combined56 additionally attempted a four-file
media click against the supplied three-file read-only host: it clicked blank
space and timed out, so subsequent PCM/video/full-case acceptance stays false.
No source/archive/capacity/unsafe-budget changes were needed outside this scope.

ViewProfile optionally observes request start `(view, request, URL const&)` and
finish `(view, request)`, after the UI client's owned request-set updates. Both
function pointers default null; the image-lifetime descriptor owns callbacks.
The URL is borrowed only during the call. Observers perform native scalar
bookkeeping, never pump/call JS or retain URL/GC storage. Finish still executes
after close while ordinary cancellation completes. Applications own endpoint
classification and transport-drain policy; these hooks alone prove no drain or
SSE handoff. All8 additive objects compile on ARM with exact authenticated cache
in `target/profile58`; actual installed observer/drain acceptance remains open.

Parent review independently passes nine lifecycle and22 input tests, the complete
ARM host suite and the integrated bare-kernel/eight-object check. The mode-only57
source manifest matches the reviewed mode code; all four QMP captures pass the
public-Page viewport oracle and the640x480 Library render was inspected. This
accepts the mode propagation fix, preserving existing bounds/panel overlap.
Observer callbacks remain null by default. Their native owner/call-local contract
is reviewed, but no installed broker or live unsubscribe/drain is accepted yet.
Output stays in ignored target/parallel-arm-integration/desktop-media-mode-review/.


Normal input checkpoint: `scripts/test-shell-input.py BOOT NEW_IGNORED_OUTPUT`
requires an actual ARM/KVM image built with `ALUMINOS_SHELL_INPUT=1 ALUMINOS_SHELL=1`
through `cargo +nightly-2026-10-26 xtask run --target aarch64 --case browser-gpu`.
The finite selector is frozen; `/shell-input` exists only in ordinary
serve_browser, while `/browser` bytes/default/Audio endpoints remain unchanged.
It exercises unchanged primary input and a newly created unprivileged browser3,
real source/destination edits and shared clipboard, revision vetoes despite focus
and selection-direction roundtrips, actual native preedit/semantic IME commit,
post-close notifications, renderer collection/join/FIFO, and resumed primary.

Actual Spark2 `artifacts/shell/normal-input63/result.txt` passes. Frozen image:
`target/xtask/logs/run-1793416299876879174-2297383/aarch64-browser-gpu-1793416329385879409-2297383`.
Executed helper, fixture, QMP, pristine VARS provenance, captures and serial are
retained together. All8 C++ objects/kernel compile;23 ARM routing tests,2 finite
selector tests,2 realHTTPS fixture tests and bootstrap policy pass. Primary
__real omission fails focus-roundtrip1 in `input59-primary-negative03`; UI callback
omission fails focus-roundtrip3 in `input59-ui-negative`. Controlled overwrite48
is the pre-admission-ordering negative;51/60/63 normal editing passes. Failed
harness admission/port attempts are retained and excluded from behavior claims.

Chinese transfer is semantic only: screenshots render tofu with the unchanged
pinned fallback bundle. Fresh CtrlL62/address64 succeeds, including native editor
selection. CtrlL60/61 and the no-repair stateful address64 replay failed after secondary
close/resumed-primary input: a disabled disconnected decoration button remained
the owned desktop document focus target, so raw keys did not reach Window.
Native navigation/history are qualified by the later navigation84 gate; primary close still rejects explicitly.
The separate finite40ms beforeinput workload exists only for a future inflight
resize diagnostic, is not entered by the normal gate, and grants no resize
acceptance. Native usable-area reflow/title reachability is still required.

Parent review matched ten native/build/fixture hashes to normal-input63, compared
the Interaction adapter with the exact pinned primary implementation, replayed
body/overlay proofs and inspected preedit and resumed-primary captures. Independent
ARM23 routing,2 selector,2 realHTTPS checks and all8 C++/bare-kernel compilation
pass. Actual omission-control captures retain selection1 where the revision veto
should leave it0. Review output is ignored under
`target/parallel-arm-integration/shell-input-review/`.
The remote wrapper forwards the explicit finite selector literally; its missing
forwarding regression fails before the fix and passes with unset/selected/invalid
values, leaving admission to the existing validator.

Desktop activation now repairs that disconnected focus target through public
focusing of the existing connected enabled launcher button. This runs only after
successful native activation of reserved UI view2 with its installer, on its own
fully-active Document. Connected focus, primary/ordinary pages, Busy and stale
rejection are unchanged. No frontend landmark, engine algorithm, timer or manual
checkpoint is added.

ARM stateful D8 address64-stateful12 passes full normal editing/IME/retirement,
resumed primary and actual CtrlL DOM/native selection. Its matched omission13
changes only ShellView.cpp and fails CtrlL with an empty D8 handler array. Fresh
address64-fresh12 passes only the fresh chord/preservation subset; its inherited
long result label is explicitly corrected alongside the retained original.
The publishable finite API test in FocusProbe.h runs only with the explicit
shell-input feature, once after a completed owned key selects the33-unit primary
address. It checks connected editor identity/selection/current shared session and
connected reload-button focus across native deactivation/reactivation, then
restores the editor, within the existing rooted realm invocation. It keeps no GC
roots across calls and adds no scheduling work.

Reproduce the published full gate with `ALUMINOS_SHELL=1 ALUMINOS_SHELL_INPUT=1`
and the authenticated D8 assets, then `python3 scripts/test-shell-input.py BOOT
artifacts/shell/focus71-normal --ctrl-l` on Spark2. Frozen image:
`target/xtask/logs/run-1793421205173763426-3220665/aarch64-browser-gpu-1793421235027070014-3220665`.
All normal/body/overlay/close/selection and connected-focus checks pass;23 ARM
routing tests and bootstrap policy pass. Removing the disconnected guard in
otherwise identical focus72 source fails the actual connected-editor assertion.
Raw QMP, pristine VARS, exact executed helpers, sources and rasters remain in
those ignored run directories. Earlier70 selected the address but missed the
probe due to a notification/ACK test-hook race;71 fixes the hook by examining
each newly completed key once. CJK glyphs, contenteditable, primary close,
inflight resize and normal app lazy-editor readiness remain open; navigation/history are qualified below.

Native usable-area reflow reserves40px above browser/application frames. The
shell overlay still covers the complete output. `shell::fit_window(&Desktop,Rect)`
returns explicit fitted native geometry; create callers must pass that geometry
through to their factory. Reflow fits live retained frames and negotiates every
non-closing viewport; reopen fits saved bounds to the current output. Native
setBounds rejects geometry outside this area before mutation. Generic Desktop
and non-shell output behavior remain unchanged.

Actual Spark2 `artifacts/shell/layout68` passes the combined-profile display/title
lifecycle gate, using frozen image invocation `run-1793417319237682507-2491497`,
boot `aarch64-browser-desktop-media-1793417349086451645-2491497`. At640x480 the
Library frame is(0,40,640,440), its public Page/content640x404 starts at(0,76), and
the full title/X renders below the panel. Physical title X closes view3 through
real collection/join/FIFO. A fresh view4 cascades to(16,56,608,408), renders actual
library file rows (the responsive card layout), closes through its X, and leaves
a live launcher. Four ordered VNC modes, latest native-body/fresh-shell/QMP pixel
proofs, pristine firmware, authenticated clock-only FAT copy and clean quit0 are
retained. This grants no media/video/full-case acceptance.

```
python3 scripts/test-shell-layout.py <combined-boot> artifacts/shell/<new-run>
python3 tests/shell-layout/test_oracle.py
cargo +nightly-2026-10-26 test -p aluminos-desktop --test lifecycle
```

Eleven ARM lifecycle tests,14 committed app-policy tests, actual C ABI/owner
suites and bootstrap policy pass. The old y0 layout fails the new regression;
three body-icon controls pass and an always-true mutation fails all3. Raw data:
layout65-red/green, layout68-apps/boundary/policy, layout67-oracle-red. Earlier65
fresh-view capture was header-only;67 had real populated rows but a false fixed
row-ROI rejection, corrected for68. Initial startup failure66 remains preserved.
Native layout is authoritative; the frontend does not repair bounds after paint.

Unsupported shell geometry is suspended by the consumer. The pinned QEMU VNC
path forwards positive sizes without a77px minimum; actual1024x64 on the layout
checkpoint reaches the owner-failure path (`layout69-small-mode-red`). Generic
Desktop/driver admission is unchanged. Shell reflow validates even an empty
Registry before any Desktop mutation; the rejection regression covers64/76px,
zero width and overflow, retained pixels, geometry, stack, focus and identities.

State keeps last-supported logical DisplayInfo, Desktop geometry, viewports and
retained leases while physical Display.info is unsupported. It hides the cursor
and skips incompatible render/presentation, but owner/network/engine tasks,
normal GC and retirement continue. Device reports are drained without routing or
queue growth. Nonadopted stale input is discarded, preserving pending focus and
release commands; held pointer/modifiers are released once. Modifier releases
remember the original keydown view. An adopted HTML key transaction finishes
through its existing ACK path. Busy release commands survive recovery. Native
capture/both absolute axes reset; the next supported mode, including identical
last-supported dimensions, fully reallocates/invalidates the output and
negotiates every live viewport. Snapshot, creation and other geometry consumers
use the coherent logical output during suspension.

`python3 scripts/test-shell-layout.py BOOT artifacts/shell/mode77-suspension
--suspension` passes on Spark2 with the frozen combined image
`target/xtask/logs/run-1793422177350243673-3408127/aarch64-browser-desktop-media-1793422207795311318-3408127`.
After the four qualified modes it holds a native title drag/Ctrl, requests64px,
checks12 drained reports and completed releases, returns to the identical logical
1024x768 mode, matches real Page3 viewport640x404 and fresh retained/output/QMP
pixels, edits the real launcher field with plain unmodified'a', restores Library,
physically closes3, opens populated4 and closes4 through collection/join/FIFO,
then opens the live launcher and acknowledges QMP quit0. Resume, fresh library,
close and final rasters were inspected. Primary's sparse client-required message
is visually restored; its uniform sparse sample does not prove populated body.
Media/video/full-case flags remain false. Initial app Open must also consume
fit_window before factory dimensions; that adapter hunk remains apps-owned.

ARM checks:25 routing, complete Desktop suite (including12 lifecycle/8 output),
14 app policy/15 feed and exported-boundary/real-owner tests,8 layout/policy
qualifier controls, all8 C++/bare-kernel build and bootstrap policy pass. Pending
release loss is red before preservation; three matched Seat mutations lose
Busy release, original modifier target or reset and fail. Always-accept suspension
classification fails8 negative subcases. Earlier73 incorrectly demanded an
unchanged primary ShellView marker (primary remains NativeView);74 missed cached
identical shell proofs;75 emitted proof before its mode acknowledgement, outside
the oracle's fresh phase.77 logs committed geometry before fully repainting and
freshly attesting pixels. All earlier data remain preserved. No engine/archive,
UI asset, unsafe budget or hardware-driver semantics change follows this fix.


Browser chrome now admits navigation/reload/history through owned native tasks.
Primary navigation calls the unchanged entry_v1_navigate. Additional ordinary
windows use the existing real-URL factory/load API; both use public Page history
and reload. Tasks capture AppWindowId, exact ViewId and owned bounded HTTPS URL,
then revalidate the same live non-application identity outside all native borrows.
Applications keep their own native profile/bindings and reject these browser
operations. URL admission rejects non-HTTPS/empty/oversized input before parsing.
No engine archive, primary implementation, host notification or input epoch changes.

The finite input diagnostic alone logs public current Document ID/readiness/URL.
That observation has its own plain signature, creates no GC roots, and does not
enter the product UI revision or dispatch any extra page event/task/checkpoint.
The additive serve_browser-only /shell-navigation/a and /b return distinct visible
per-response markers and input-value paint markers, with no timer. Existing
/browser bytes/default and Audio/Desktop handlers are unchanged; real trusted TLS
controls check isolation, response freshness and the pinned baseline byte hash.

`python3 scripts/test-shell-navigation.py BOOT artifacts/shell/NEW` passes on
Spark2 against the frozen image
`target/xtask/logs/run-1793424491113791658-3839351/aarch64-browser-gpu-1793424521584923026-3839351`.
Actual `artifacts/shell/nav84-public-page` requires primary and secondary navigate,
back/forward, fresh reload HTTP/current document/response-specific pixels, real
post-reload editing and painted value, ordered secondary collection/FIFO/native
removal, resumed primary painted editing, rejected plain HTTP with unchanged
current document, and QMP quit0. Actual n glyphs and value echoes in83 were
inspected;84 uses identical native code plus a stronger executable retirement
order predicate. History accepts saved document/marker restoration without GET;
this pinned run performed new requests on traversal. It never requires a globally
fresh identity for history, only the correct active document/content.

Matched old unsupported navigation bindings in79 and final85 fail first primary
navigation. Final84/85 frozen manifests differ only in NativeBridge.cpp: two
early false returns reproduce the original unsupported navigation/history behavior.
Five qualifier controls reject stale/incomplete/wrong documents, wrong response
identity and reordered/incorrect retirement; cached-history restoration is a
positive control. Permissive document/marker and stale-response-color mutations
fail. Normal and diagnostic4-object compiles, all8-object/bare kernel build,
existing HTTPS/audio fixture checks, full ARM xtask host-test and source policy
pass (nav84-host-test.log). Default and
explicit Browser host paths register the new TLS and qualifier tests.
Earlier80 was a harness cache error across a new history Document;81's native
caret-only edit gate captured before paint, so it is not rendered-edit acceptance.
Their data and82 compiled-only candidate remain retained;83/84 require the actual
input-value paint marker. Primary close, resize while input is inflight,
contenteditable/general CJK fallback and normal app lazy-editor readiness remain
unaccepted. No full shell/media completion follows this milestone.

## Bounded x86 additive build parity (2026-10-31)

Both compile helpers accept `--target aarch64|x86_64` and reject a mismatching or
ambiguous NativeView command. CPU/ABI flags remain those of the selected database;
no native-surfaces define is invented. Both accepted SDKs use the same pinned
ARM-hosted compiler4060e277…, independently of guest architecture. Ambient include
paths are removed; compiler, database, source/header and command records accompany
objects under ignored output directories.

The old x86 base SDK has obsolete native frontend declarations. The helpers stage
the exact public headers used by its pinned system-input-02/quit derivative:
NativeView.h c6affe95…, interaction-v1.h36e0f8b4… and browser-v1.h77a0b4c2… .
These are byte-identical repository headers, with checked hashes; no class layout,
engine object, archive, SDK file or browser algorithm is changed. This follows the
existing x86 compatibility-entry header overlay. Surface-only includes remain
conditional on the actual closure's native-surface flag.

Actual Spark2 database:
`/home/crab/Projects/AluminOS-cxx-entry/build/x86_64-browser/compile_commands.json`
(SHA618b8a2fed59a45cb8dea27a8329104615532868b4713c422d7e36c5229c60c1).
From the dedicated `AluminOS-shell-ec5c1a1b-x86` source directory:

```
python3 -B personality/browser-shell/compile.py <database> target/x86-shell04 --target x86_64 --input-probe
python3 -B personality/derp-desktop/compile.py <database> target/x86-app05 --target x86_64 --shell-header personality/browser-shell/Bindings.h --embedding-headers personality/browser-shell
python3 -B personality/browser-shell/test_compile_inputs.py
```

All eight objects are real x86-64 ELF; the same eight also compile against the
original ARM closure (`target/arm-shell04`, `target/arm-app05`). Four controls pass;
wrong-target, changed-header and changed-compiler mutations each fail. Old ARM-only
helper, obsolete header and unconditional surface-header compile failures remain
in `artifacts/shell/x86-parity/`. Final per-object commands/provenance and object
headers are retained there. That checkpoint qualified builds only; the subsequent runtime results follow.

The original x86 closure uses the existing cloned, owned BGRA `Frame` callback.
`State::present` now validates the live view identity before reading pixels and
routes copied shell/secondary images through the same retained Desktop. Shape,
stride, format and premultiplied bytes are validated by `copy_image`; the immutable
Image owns its bytes before the exactly-once foreign Frame release, outside the
State borrow. The primary branch and original archives remain unchanged. This
fallback performs full snapshot copies; it is not a zero-copy performance claim.

Actual Spark2 Q35/TCG 8GiB/one-CPU regression12 rejects shell frames while its
primary page renders. Regression13, differing only in `kernel/src/browser_services.rs`,
shows the real EffectWeb panel and physically opened launcher over a populated
primary; retained body/overlay equality and white/wrong-view negatives pass:

```
python3 -B tests/shell-replay/verify_snapshot.py RED_DIR GREEN_DIR BEFORE_MANIFEST AFTER_MANIFEST
```

Data: `artifacts/shell/x86-parity/snapshot12-red-input` and
`snapshot13-green-input`; manifests are under frozen runs
`run-1793435738128195529-1746026` and `run-1793435845947819863-1767741`.
The latter also passes primary revision-veto/clipboard interactions, but its full
input run times out with URL keys still processing. It does not qualify secondary
input, close, navigation or modes. The bounded driver now awaits actual x86 UI key completions before starting the
document deadline; later input results below use that correction.

URL factories now share only initialized/rooted client creation with the HTML
factory. URL startup performs one `Page.load(url)`, matching NativeView; it no
longer starts an asynchronous dummy `load_html`/srcdoc navigation first. Identity
consumption, partial-producer quarantine, installers/profiles and the public ABI
remain unchanged. Real HTML clients still use `load_html` after rooting.

On Spark2, `factory17-input` passes the complete x86/TCG normal input + post-close
CtrlL gate: real secondary content/café glyphs, revision vetoes, shared clipboard,
preedit/semantic IME commit, ordered renderer retirement/FIFO/native removal,
resumed primary editing and connected-focus controls, then QMP quit0. Frozen run:
`run-1793437571073897702-2088631`; `source-match.json` authenticates only
`Embedding.cpp` changing from the inspected white-body negative15, with identical
executed helper bytes. Diagnostic16 also populated under different copy/paste
and read-only tracing, so the earlier factory is not claimed to fail every time.
All raw negatives remain. Both target C++ compiles and the affected ARM23/KVM
normal-input/close/CtrlL regression pass. Further x86 results follow. CJK glyphs still
render as missing boxes; only semantic commit/clipboard parity is qualified.

For explicit x86 functional replays use `--target x86_64`; ARM/KVM remains the
default. The x86 URL driver awaits each matching adopted/completed UI key token
before the existing document deadline. Enter is outside that pacing section
because it can move native focus to a newly created view. It does not change any
guest timer, input algorithm, checkpoint or timeout.


Bounded x86 parity terminal results (Spark2 dedicated source tree):

- `factory17-input`: normal primary/UI/secondary input, shared clipboard,
  preedit/semantic commit, ordered secondary close and stateful CtrlL; quit0.
- `nav18-navigation`: both browsers' navigation/history/fresh reload and painted
  edits, ordered secondary close, resumed primary and rejected HTTP; quit0.
- `inflight24-inflight`: actual browser key/mode/ACK plus exactly one painted b;
  UI resize-Busy/ACK/retry/viewport and the consumed x86 a glyph; quit0.
- `modes26-icon`: four modes, responsive primary/secondary content, physical
  title move/corner resize, 64px suspension/drain/release/same-size resume,
  unmodified input and visible title-X/retirement; quit0. Per-stage capture and
  exact checked serial boundaries are in stages.json and result.json.

All paths are under `artifacts/shell/x86-parity/`. Native-source comparisons,
executed helpers, pristine firmware provenance, frozen images/commands, QMP and
all failed captures remain there or under the linked `target/xtask/logs/` runs.
Earlier13/14/19/20/22/25 host-oracle/protocol negatives are not global runtime
failures;15 is the inspected white secondary. Diagnostic16 populated, as noted.

Reproduce against a fresh explicit BrowserGpu+Shell input image and original
architecture-matching closure (no trial CPU/video candidate):

```
python3 -B scripts/test-shell-input.py BOOT artifacts/shell/NEW --target x86_64 --ctrl-l
python3 -B scripts/test-shell-navigation.py BOOT artifacts/shell/NEW --target x86_64
python3 -B scripts/test-shell-inflight.py BOOT artifacts/shell/NEW --target x86_64
python3 -B scripts/test-shell-modes.py BOOT artifacts/shell/NEW --target x86_64
python3 -B -m unittest discover -s tests/shell-replay
python3 -B -m unittest discover -s tests/shell-inflight
python3 -B scripts/arch-check.py
```

The mode qualifier consumes true Page viewports and latest source/output pixels,
not backing allocation size; padded stores are a positive control. Its fixed-right
and fixed-bottom CSS markers independently require responsive layout. The explicit
x86 glyph reference preserves the ARM default and rejects blank, changed pixels,
wrong geometry and actual pre-edit URL captures. A recreated-editor cache now
requires a real focus/identity transition rather than demanding a retired DOM ID.

This scope does not qualify primary close, contenteditable/general CJK fallback,
normal app lazy-editor/clipboard/feed completeness, media/video, default promotion
or bootstrap753. Rust unsafe ceilings and public FFI signatures do not change.
Original engine archives/primary entry remain unchanged; x86 uses owned copied
frames. Development pauses after this bounded handback.
