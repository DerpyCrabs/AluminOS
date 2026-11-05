# EffectWeb desktop shell

This is the UI-only Ladybird view's frontend. The native compositor retains
browser textures below a transparent shell surface; this app draws the panel,
launcher and 36px title decorations. It covers desktop pixels outside browser
body rectangles and clips lower chrome against upper native windows. It never
draws substitute browser content or invents successful native lifecycle changes.

`window.aluminosShell` supplies the typed `ShellBridge` in `src/model.ts`.
The module installs a listener and finishes loading before the embedding grants
the document its native methods. The embedding then dispatches
`aluminos-native-ready` on the document; this mounts the shell or menu exactly
once. Neither loading nor a premature event calls missing native methods.
Window/view IDs and revisions are strings to preserve all 64 bits. After native
changes, the owner dispatches `aluminos-shell-state` outside its Desktop borrow;
the frontend rereads the immutable snapshot. Calls return whether an action was
accepted. Close/flush completion remains native; no state is removed optimistically.
Native window order is bottom to top. Task buttons keep their first-observed
order through raises, using opaque IDs and current snapshot records. Closing
removes a task only after the native snapshot removes its window; a later reopen
appends it if its absence was observed. Chrome and masking still use native
z order. Body input belongs to the browser; the shell view
receives panel/decorations input. Native and DOM gestures must share one owner.

Panel, launcher, error and visible chrome slices register their measured rectangles
through `commitFrame(layoutRevision, regions)`, after that revision has been
applied to the DOM. The native compositor preserves these
regions above browser textures and route their input to the shell, even where
they overlap a browser body. This includes the resize handle inside each body:
the same clipped title/resize geometry owns both drawing and DOM input, without
a second native drag. EffectWeb DOM lifetimes unregister removed surfaces;
measurements are rounded outward, clipped to the output and refreshed on resize.
Identical registrations within the same layout revision are coalesced. A new
layout revision commits even when its rectangles are unchanged. The actual
display-list submission retains this layout, and raster completion publishes
its geometry and input regions together. Rejected stale commits invalidate
future recordings until the frontend commits a current snapshot. Semantic
control targets (launcher address, application launch, launcher toggle) travel
with the same frame and are observable through the guest trace. Opaque rectangular bounds have no external
shadow. The ARM DOM regression checks visible title/resize registration, launcher
promotion over browser content, popup removal after launch and chrome removal
after the native window snapshot changes. Prior bundles fail those gates.
The promoted resize corner has an explicit opaque background; its gradient
does not depend on alpha exposing the retained browser. The bundle test loads
the emitted stylesheet and checks that opacity contract as well as DOM routing.

Browser frames expose `navigate(id,url)`, `back(id)`, `forward(id)` and
`reload(id)` through that same bridge; the native engine owns URL/history state.
Address-entry drafts and task-button ordering are frontend presentation state;
native ownership of geometry, URL/history and lifecycle is unchanged. Optional `canGoBack` and
`canGoForward` flags disable unavailable history controls. The production-bundle
DOM regression verifies exact 64-bit identities and navigation dispatch, and
fails against the prior bundle without browser controls.

The launcher opens Derp through `openApplication('derp')`; the native app role
chooses the root target and allocates its window. A rejected launch keeps the
launcher available and shows an error. An accepted retry clears that error and
closes the launcher, but creates no frontend window before the native snapshot.
Browser launch uses the same admission/error lifecycle. The launcher scrolls
within the current output bounds. ARM production-bundle tests cover rejected
launch, retry and native-state ownership; physical Derp launch remains a guest
integration gate.

The read-only derp-workspace reference at
`e6a69a15ae785526dd2603503f6e5ccb5658308d` informs native-owned window state,
clipped title/control geometry, taskbar interactions and focused/unfocused chrome
colors. Solid, CEF, its wire protocol and Linux services are not dependencies.
Maximize/restore and tile/restore now use the same admitted native `setBounds`
path as ordinary movement/resizing. Minimize, virtual desktops and general edge
resize remain separate work; no hidden frontend window registry substitutes for
native composition.

An initial Ladybird shell capture exposed missing decorative Unicode glyphs.
Chrome icons now use inline SVG paths and retain explicit button labels. The ARM
production-bundle test verifies SVG namespaces and unchanged native dispatch;
guest capture confirmation of those icons remains part of embedding acceptance.

Native output changes, focus changes, closing or removal cancel an outstanding
DOM drag so coordinates from the old state cannot move a reflowed window. Address
drafts for removed windows are discarded. The ARM production-bundle DOM test
reproduces a pointer move after output reflow: the prior bundle incorrectly sends
setBounds, while the corrected frontend emits no stale geometry command.
Dragging also requires native focus admission and a successful snapshot refresh.
It starts from the current focused window's refreshed bounds. ARM bundle tests
reject the prior behavior that moved after a failed focus and used stale bounds
when the native owner changed geometry during focus.

Ctrl+L selects the focused browser's address field using its opaque window ID.
With an application focused, it opens and selects the launcher's address field.
New launcher fields receive focus through their DOM mount lifetime; no timer or
native window-focus call is used. Alt/Meta combinations pass through. The ARM
production-bundle DOM test fails against the previous bundle and passes both
focus paths, selection and unchanged native dispatch with the new bundle.
Physical Ladybird keyboard/focus acceptance remains an integration gate.

Stable-task verification reproduces the old production bundle moving its buttons
when the native stack reverses. Five ARM model tests and the production DOM test
pass with exact64-bit IDs, current title/closing metadata and unchanged native
chrome order. An actual ARM/KVM finite shell-input replay additionally raises the
primary browser through exposed content, verifies its first selected task stays
put, activates the secondary from the second task, then observes real
collection/FIFO/removal and the remaining first task. All three retained-body/
overlay/QMP captures were inspected. Its helper waits the native activation ACK
before a new content click; the earlier raced-click failure remains preserved.
Frozen invocation: `run-1793421768223277689-171755`, on Spark3's parent review tree.
Replay: `artifacts/parent-task-order/native02/`; parent review output stays under
ignored `target/parallel-arm-integration/task-order-review/`. The authenticated
FAT copy changes only boot-time and uses pristine firmware. The bootstrap's
ordinary Google classifier is intentionally unverified for this finite input
profile; it is not the physical task-order result. No engine/input/archive
change is part of this frontend correction.

Build with Node26/npm on an ARM runner:

```sh
python3 ui/shell-web/build.py
```

Dependencies, intermediate sources and production assets go under ignored
`target/shell-web/`; there is no source-tree node_modules or dist. The exact
EffectWeb0.15 runtime distribution matches the reference project's built runtime
at `63059f896401ad14179f814899977cd016246610`; compiler0.15 and Effect4.1 are pinned
in package-lock.json. The reference project is read-only.

ARM verification on spark-2 uses the dedicated root
`~/Projects/AluminOS-shell-web-parent`. Four geometry regressions verify exact
transparent regions, occlusion and reachable drag/resize bounds. One production
bundle DOM test verifies real rendered controls, native identity preservation,
launcher/focus/close dispatch and native-event-driven removal. The test uses a
mock native bridge in happy-dom, so it does not prove guest integration, browser
composition or Ladybird interaction. Those gates remain open until the embedding
track boots the actual shell profile. Coordinator logs are retained under
`target/shell-web/arm/`, including the pre-implementation geometry import failure.

## Workspace layout and appearance

The maximize button and title double-click request the whole usable output below
its40px panel. Restore requests the saved floating geometry, clamped to a changed
output. Admission failure keeps restore history. Tile windows lays out all live,
nonclosing native windows with integer edges and positive bodies; Restore layout
returns their saved floating bounds. Retiling preserves the prior preference
unless the user explicitly moved/resized that window. Removed identities drop
restore history. Only native snapshots determine actual geometry and lifecycle.
Title double-click has a production-bundle DOM regression; physical qualification
uses the maximize button.

The launcher provides Default, Caffeine and Cosmic Night palettes in dark, light
and system modes, using the reference `app-theme` envelope
`{state:{palette,mode},version:0}`, legacy preference keys and `data-theme` names.
Unavailable storage still permits session changes. System mode subscribes to one
media-query lifetime; explicit modes ignore that preference. Palette changes keep
input DOM identities and address drafts. Neutral OKLCH tokens use the exact
pinned CSS converter's sRGB fallback values, avoiding the current renderer's
low-lightness Lab difference; the fixture regression derives every neutral token
from the original reference declarations. Escape dismisses the launcher and
releases its promoted mask. Native retained bodies remain visible through the
transparent root; palette tokens apply to opaque shell surfaces.

Reference inputs were read without editing the original project:
`derp-media-server` revision68ce81bb, `src/globals.css` SHA256b046fa6f… and
`src/lib/state/theme-store.ts` SHA2564e715aee…. No server, Linux workspace protocol,
process or compositor was imported.

The focused executable regressions cover native admission/restore preferences,
integer tile coverage, opaque IDs, partial rejection, reflow clamping, theme
format/legacy fallback, system preference and actual production DOM controls.
Actual ARM guest results and retained failures are in
[the workspace gate record](../../tests/shell-workspace/README.md).

## Application server selector

The panel's Server popup consumes the native `window.derpConnection` bridge.
Connect, Retry and Disconnect use the returned immutable snapshot and the
existing shell state event; the native connection revision is part of the shell
metadata signature. No polling timer or second window/session registry is added.
The selected server stays visible during a pending switch. Only a real native
feed event can produce Connected; accepting an origin is not a handshake.
In AluminOS uses the optional native `inOsAvailable` capability. Missing/false or
unknown snapshots keep it unavailable; native true enables selection while no
switch is pending. The handler rereads the native snapshot before admission, so
a stale enabled button cannot use revoked capability. Bundle presence is not a
capability. The production native route remains unavailable until installation.

External origin validation belongs to the native HTTPS/DNS authority. Admission
errors retain the entered draft and native selection. Snapshot failure leaves
the mandatory desktop/window refresh operational, shows unavailable, and offers
Refresh status without inventing a desktop revision. An installed bridge with
an unknown snapshot disables Derp launch; the launch handler also obtains a
fresh admissible snapshot before calling native launch. Images with no optional
connection bridge keep their existing native admission path.

Fifteen model/theme/layout/connection controls and the emitted-bundle DOM test
pass on Spark2 (`artifacts/workspace/connection-shell05.log`). The DOM test covers
opaque generation strings, pending versus selected state, rejection, retry,
disconnect, unknown-state disabled/guarded launch and same-revision read recovery.
The actual ARM/KVM `server-controls01` run verifies native snapshot presentation,
physical HTTP/IP rejection, Disconnect, Retry to Connecting, Escape and clean
quit. Its invalid-origin and disconnected captures were inspected. The earlier
`server-unavailable01` guest qualifies desktop survival under the real rejected
shell-controller lookup, fixed separately in main6ab00562.

A feed-backed positive external connection and app close/veto during switching
remain separate integration gates. The bounded repeated workspace replay found
a native GC/exception fatal; no selector or stability completion is inferred
from the component checks above. Raw captures/registers and the parent-owned
investigation remain under `artifacts/workspace/stability-cycles01/`.

The native-availability followup passes TypeScript,16 model/theme/layout/
connection tests and the emitted-bundle DOM test on Spark2
(`artifacts/workspace/in-os-ui-green02.log`). The old hard-disabled control fails
the native-true DOM regression in `in-os-ui-red01.log`. Coverage includes missing
capability, native false/true, revocation after rendering, switching, getter
failure/recovery, close-veto rejection and pending-versus-committed Connecting.
This is component evidence with a mock bridge. The current native capability is
false and no live in-OS installation or Connected guest claim follows from it.
