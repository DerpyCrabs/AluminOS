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

Full acceptance remains open: shared per-view system Interaction/clipboard/IME,
physical browser creation/navigation/history/primary close, app veto/reopen,
and integrated multiview display-mode/media workflows. Navigation methods and
primary close still explicitly reject; source compilation is not guest evidence.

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
