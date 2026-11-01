# Native window policy

`Desktop` owns its retained `Scene`, finite window list, focus, pointer state and
capture. Drivers call the ordinary `InputSink` boundary with complete native
batches; no events travel through sockets or serialized protocols. The owner
serializes calls. Keyboard events are deliberately left for system interaction
and the focused frontend; this crate does not compose text or own a clipboard.

`add_window` creates a clipped body and title; IDs are scene-local and never
reused. Clicking raises the hit window and retains its subtree identity. A primary press on a title starts movement capture; an opted-in bottom-right
corner starts resize capture. Releases or lost input cancel capture;
loss hides the pointer until both absolute coordinates are known again. Motion
updates the retained node; `render` uses the shared renderer and caller-owned
frame. Pointer coordinates scale to the output's inclusive pixel endpoints.

Initial policy keeps a dragged title on screen and clamps horizontal position.
Windows begin within the output; content may extend below it and is clipped by
the renderer. Opt-in resizing requires fully visible initial bounds and keeps the complete
window visible while moving. There is no app authorization boundary, decoration
text, general keyboard focus delivery or multi-output policy yet.

## Resizing

`set_resizable(id, true)` adds a visible corner handle. Drag its 12-pixel hit area
to change width/height while retaining the origin, application image and scene IDs.
`bounds(id)` supplies the current outer geometry (body height excludes the 36-pixel
title). The caller opts in only when it can handle a changed body size; existing
windows remain fixed-size. Root/title/body clip/handle update together. Resize
motion allocates nothing; enabling/disabling uses the caller's normal scene mask.
Releases, report loss, removal and disabling cancel resize capture.

The actual x86 input guest now passes title drag, corner resize, ordered keys and
independent whole-raster verification. [ADR0085 and evidence](../../tests/window-resize/README.md).
Browser viewport negotiation now uses this capability through its owner queue;
[ADR0086](../../adr/0086-browser-viewport-resize.md) records the genuine x86 proof.

## Historical evidence

Spark3 isolated snapshot:
`/home/crab/Projects/AluminOS-runs/input-workspace.mtWXVX09`.
`desktop-red.log` fails with the missing Desktop API. `desktop-green.log` passes
three interaction/rendering tests plus the five existing scene tests after
adding subtree raise. `desktop-final.log` passes the three focused tests after
bounding initial positions. `desktop-arm.log` and `desktop-x86.log` prove both
freestanding library builds. Tests inspect actual rendered overlap pixels after
raising and dragging. This is not evidence of guest pointer input or scanout;
those remain parent integration gates. All compilation and tests ran on Spark3.
The initial-position check rejects negative origins and origins outside the
output, preventing unbounded drag offsets. This is a window policy restriction,
not a claim that arbitrary application coordinates are safe to adopt unchecked.

The native guest scenario in `kernel/src/input_guest.rs` now consumes real native
batches into this same scene, requiring focused `a`/`b` presses and releases plus
an actual title drag before its completion predicate holds. Two focused host tests
pass in Spark3 `input-integration.z80duxf6/desktop-guest-green.log`; the missing
source baseline fails in `desktop-guest-red.log`. Tests inspect final frame pixels
and reject key-only, missing-release and lost-report scenarios. Device polling,
QMP injection and scanout are still pending; these are not simulated guest results.

## Shell lifecycle

`aluminos_desktop::shell::Registry` maps app identities to retained `WindowId`s
and monotonic `ViewId`s. `create` always creates a distinct app; `begin_close` /
`finish_close` implement an owner-local close handshake with stale-token rejection.
A failed flush cancels close. `reopen` restores geometry with new window/view IDs.
Stop the engine producer before completing a successful close; native registry
removal alone does not retire engine work or display DMA. See ADR0124.

ARM-only checkpoint verification (spark-2, nightly-2026-10-26, eight jobs):
`cargo test --offline --locked -p aluminos-desktop -j8` passes. Behavioral red
`guest-lifecycle-red.log` fails because `a` leaves old body pixels visible; green
passes after native close/reopen wiring. Logs remain in dedicated remote
`~/Projects/AluminOS-shell-ec5c1a1b/artifacts/shell/`.

`cargo xtask run --target aarch64 --case input --timeout 180` passes actual KVM
input and independent baseline/final whole-raster checks. Exact immutable run:
`target/xtask/logs/run-1793396392135146317-2738402/`, guest evidence
`aarch64-input-1793396411399473873-2738402/` in that dedicated remote checkout.
Rendered final output was inspected. Initial failed host-test/firmware attempt is
retained separately under `run-1793396279969285995-2706683/`; it is not a pass.
No Ladybird-rendered shell or complete desktop acceptance is claimed here.

## Fallible retained publication

Shell image/hit-region, body and bounds updates prepare metadata before
publishing. `NoSpace` preserves old pixels, geometry, hit regions, damage and
surface-reader ownership. Prepared overlay images replace one existing Scene
node without allocation; successful masks are reused until geometry changes.

Run the Desktop tests remotely with an explicit root target directory:
`cargo +nightly-2026-10-26 test --offline --manifest-path ui/desktop/Cargo.toml --target-dir target/desktop-tests`.
Scene batch rendering tests use `ui/scene/Cargo.toml` with the same target dir.
Actual guest interaction remains a separate verification step.

## Context surfaces

`PopupParent` anchors a surface to a window, another popup, or the desktop.
Popups are root scene nodes, so they can extend beyond their parent's clip.
Native placement keeps the anchor when a window moves and constrains nested
menus to the output. Window retirement/focus changes retire their transients;
a mode too small for a menu retires it. Pixels and input appear together only
after the UI's `ready()` and a matching subsequent display-list capture. Early
blank captures and late retired frames cannot acquire input or resurrect a menu.
The seat owns the popup grab, restores focus, and consumes outside-click and
Escape/Tab pairs without dispatching them to covered controls.

The JS contract and built-in integrations are documented in
`personality/browser-shell/BINDINGS.md`. Rendering and actions still run in the
shared engine; retained placement and native dismissal do not wait for JS.

Remote regression commands:

```sh
cargo +nightly-2026-10-26 test -p aluminos-desktop
cargo +nightly-2026-10-26 test --manifest-path tests/browser-input/Cargo.toml --target-dir target/browser-input
python3 ui/shell-web/build.py
python3 -B tests/desktop-ux/run_x86.py --image target/desktop-flow/image-menus08 --fixture target/desktop-flow/fixture-menus06 --output target/desktop-flow/menus-next --bundle /home/crab/Projects/AluminOS-mind/target/qemu-bundle --stages menus
```

Prepare a fresh owned fixture with `menus.prepare(source_fixture, new_fixture)`
from `tests/desktop-ux`. The scenario covers desktop/title/browser menus,
maximize/restore, nested selection/reopening outside the parent window, and
scanout dismissal during a finite JS task. `mind:target/desktop-flow/menus08/`
passed with 1.864 ms dismissal during 600.022 ms of blocked JS; rendered title
and submenu captures were inspected. Rust and frontend regressions passed;
Spark's normal x86 build and ARM C++ compilation passed. This is not an ARM VM
qualification. Local logs/captures remain under `artifacts/engine-contexts/`;
failed runs `menus02`, `menus06`, and `menus07` remain on mind. They exposed
premature blank-frame publication and a dropped diagnostic mode line. Mode
admission now also consumes the complete scanout transaction's output extent.
