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

## Shell hit-region invalidation allocation fix

`set_shell_interactive_regions` now reads old Copy rectangles in place instead
of cloning the whole old vector solely to invalidate them. Validation,
invalidation order, hit-map publication and retained image ownership are
unchanged. The production regression uses an installed shell canvas and browser
surface, 512 valid old rectangles, and one moved popup. Before: 9 allocations /
8,608 requested bytes, including the unnecessary 8,192-byte clone. After:
8 allocations / 416 bytes. Rejecting that clone allocation aborts the old
implementation; the fixed update succeeds without requesting it.

The tests compare every rendered pixel and hit point, both old/new dirty
rectangles, retained-reader exclusion and original surface backing addresses
after retirement. Run remotely with `CARGO_BUILD_JOBS=2 cargo test -p
aluminos-desktop --test shell_region_allocation -- --nocapture`. The full
Desktop suite passes 59 tests; source policy passes. This removes the old-list
copy; the remaining compositor metadata allocations are outside this fix.

Spark2 raw evidence is under
`/home/crab/Projects/AluminOS-workspace-20261031-688be682/artifacts/ui-region-clone/`:
`red-final01.log` restores the exact original production method in an isolated
snapshot and uses the same final regression source as `green01.log`.
`red-final-provenance.json` records hashes. `desktop01.log` and `policy01.log`
retain the broader checks. Initial `red01.log` is preserved. No guest or kernel
image build was run for this fix; the cancelled three-window feature wrote no
files or artifacts.

## Atomic shell-region publication under metadata exhaustion

The next repair makes `set_shell_interactive_regions` and `set_shell_content`
prepare fallible mask, cropped-image leases and damage metadata before publishing
anything. One prepared image batch replaces the content of the existing overlay
node through allocation-free `Scene::update`; it preserves identity and draw
order without inserting/removing individual region nodes or cloning the batch
while painting. Pixel storage remains shared. Clearing the overlay releases all
region readers together. Existing non-transactional Scene insertion policy is
unchanged.

The original 18dc implementation aborts when the first viewport-vector allocation
is rejected (`red-baseline01.log`). A diagnostic variant changing **only** that
first reserve to fallible exposes the ordering bug: `NoSpace` leaves the new hit
map with old pixels (`red-fallible02.log`); image replacement also retains the
rejected candidate (`red-content01.log`). Those variants and failed tests remain
archived separately; they are not described as baseline recoverable failures.

The fixed production regression rejects all 68 preparation allocation ordinals
across full/empty/already-pending damage, unchanged mask, identical pixels and
changed pixels. Every rejection returns `NoSpace`, preserving every old pixel,
hit point, pending damage and original retained surface; the rejected candidate
is writable again. Every case then retries successfully. Six success sentinels
also check the complete new raster/hitmap. Scene differentials cover ordered
images, clipping/translation, alpha, both input/output channel formats,
overlapping partial damage, unchanged padding and reader retirement. Reversed
image order is an explicit negative; publication/clear run with all allocations
rejected and request none.

On Spark2, `CARGO_BUILD_JOBS=2 cargo test -p aluminos-desktop -p aluminos-scene`
passes 87 tests (`suites02.log`). After adding pending-damage and draw-order
negatives, the affected transaction and image-batch fixtures pass
(`green03.log`, `batch04.log`); source policy passes (`policy01.log`). Reproduce
with the same command, or select `--test shell_region_transaction` in Desktop
and `--test image_batch` in Scene. Raw logs, intermediate red sources and final
hash manifest are under the same owned remote checkout in
`artifacts/ui-region-transaction/`. Initial test-oracle/compile/setup failures
are retained. The earlier no-clone regression still passes.

No guest/image build was run. Proposed later visual gate is a bounded existing
ShellInput popup open/move/close with before/after scanout and body hit checks,
after parent integration/release. Allocation faults are qualified by the actual
production host regression, not by a proposed guest. Other Desktop geometry
mutations and renderer scratch allocation policy are outside this transaction.

## Skip already-published overlay-mask preparation

A clean `render_pending` still rebuilt the shell mask after successful geometry
publication. The actual two-populated-window/popup regression measured 15
allocations / 1,072 requested bytes for an empty flush, which returned `NoSpace`
when its first unnecessary reserve was rejected. A four-by-four-pixel repaint
requested 21 allocations / 2,096 bytes. A private dirty bit now skips the
already-published mask: empty flushes request zero allocations and the same
pixel repaint requests 6 / 1,024 bytes. These are allocation measurements, not
guest CPU/timing results or a claim that rendering allocates nothing.

All existing geometry/hit/image refresh calls remain. Refresh marks the mask
dirty **before** fallible preparation and successful publication clears it, so
failed geometry refresh is retried rather than silently painting a stale mask.
The regression compares pending output with a separately recomputed mask after
bounds, focus, popup, body/shell paint, add/remove, actual native pointer drag,
output shrink/growth, clear and reinstallation. It retains the current producer
image during output growth. Initial oracle failures incorrectly supplied a new,
larger producer image; the unchanged baseline failed at the identical pixel,
and those logs remain archived. No geometry error-transaction policy changed.

On Spark2, the affected full Desktop suite passes 66 tests (`desktop07.log`),
and the final six-test fixture including the paired repaint measurement passes
(`green09.log`); source policy passes (`policy09.log`). Reproduce with
`CARGO_BUILD_JOBS=2 cargo test -p aluminos-desktop --test shell_refresh --
--nocapture`. Tests reject allocations during no-work flushes, exercise failed
preparation/retry, and verify exact pixels/damage and original SurfacePool
reader/backing identities. Original/final baseline reds, a rejected missing-dirty
mutation, raw logs and source hashes remain under the owned Spark2 tree in
`artifacts/ui-clean-flush/`. Generated output is not committed.

### Integrated validation (ARM check passed; popup pending)

The released combined check used a fresh ignored owned snapshot of main
`048863ff`, explicit `contextinitialized-runtime01@cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411`,
standard-frozen authenticated browser inputs, unchanged selector assets4607,
fixture80a80 and legacy idle. No allocator/runtime promotion or Apps backend is
part of this repair. With the frozen input directory and existing pinned SDK/
assets passed through their normal environment variables, the minimal combined
Rust check is:

```sh
cargo +nightly-2026-10-26 check -Zbuild-std=core,alloc -Zbuild-std-features= --locked \
  -p aluminos-kernel --bin aluminos-kernel --release --target aarch64-unknown-none \
  --features test-browser-shell-input --target-dir target/ui-compositor-verify01/check -j2
```

Only after separate parent build/guest release, use the existing ARM helper:
`python3 -B scripts/test-shell-workspace.py OWNED_BOOT OWNED_OUTPUT
--server-controls`. This existing bounded mode captures the populated native
body, opens the Server popup, physically edits its field, exercises rejection/
disconnect/retry, dismisses it with Escape, and requires current body/overlay
pixel proofs and QMP quit/exit0. Inspect before/open/dismissed scanouts for popup
clipping and body restoration; preserve exact source/ELF/input/helper pins and
all failures. This is a one-body popup gate, not two-view/stability/performance
acceptance. The two-view geometry matrix remains executable host evidence.
The ARM check passed in 20.36 seconds. All eight actual shell/Derp C++ units
produced objects; their commands, source/object hashes, compiler pin and 1,162
unique current dependency-file hashes are retained. Source and original/owned
cb26 inputs remained unchanged. This authenticates the current SDK bytes, not
historical SDK object reproduction. Full logs/inputs/commands are under
`artifacts/ui-compositor-check01/`; the eight-unit receipt is
`cpp-receipts/result.json`, SHA256
`698addedf0ac25e604dc891458b8d0d8a1910b4e10b647ff903f8c8dc4555532`.
The popup replay remains pending. No qualification mode, image or guest was
created.

## Prepare body damage before replacing producer readers

`set_content` now uses the existing fallible tile/damage preparation helpers
before its allocation-free Scene update. A rejected preparation returns
`NoSpace` with the old body reader, pixels and damage intact; the rejected
candidate is immediately writable and can be retried. Extent changes prepare
only full-body damage, avoiding an unused dirty-tile vector (measured smaller
replacement: two metadata allocations before, one after). No Scene allocator,
input/focus, native lifecycle or kernel service policy changed.

The actual original setter aborts its isolated child on a rejected 64-byte tile
metadata request (`red01.log`); it did not return a recoverable error there.
The production regression faults all 11 preparation allocations across changed
pixels, pending/full damage, smaller extent, offscreen-only changes in an
oversized image, and first body admission. Identical visible pixels also retain
correct replacement ownership without damage. Each failure preserves old pixels,
damage and readers, releases the candidate, then retries; seven success sentinels
check the entire raster/hitmap and final backing-address reuse. The obsolete
extent-vector allocation has a separate baseline failing regression
(`extent-red03.log`).

Spark2 full Desktop tests pass 69 (`desktop02.log`), and the final three-test
body fixture plus source policy pass (`green04.log`, `policy04.log`). Run
`CARGO_BUILD_JOBS=2 cargo test -p aluminos-desktop --test
body_content_transaction -- --nocapture`. Exact red/final source, logs and hash
manifest remain under the owned remote checkout in
`artifacts/ui-body-publication/`. This body repair is newer than the successful
048863 combined ARM check above; its affected combined check and popup replay
remain pending parent review/release. No image or guest was prepared.
