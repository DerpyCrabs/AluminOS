# Ladybird desktop embedding and retained UI composition

Status: scoped source review accepted; physical composition/move/resize verified.
Factory retirement,
additional windows, native applications and complete browser chrome are not yet
accepted. This does not change the single process/address space/privilege model.

The existing browser initializes the engine once and keeps its unchanged
NativeView and entry contract. An additive ShellView PageClient uses that VM for
the EffectWeb/effect frontend. Its per-document installer attaches direct typed
NativeFunctions before scripts execute. No URL/network RPC, helper process or
Linux display protocol is introduced. The borrowed ViewProfile optionally shares
application cookies and local storage; SessionStorage always belongs to its view.
The profile, jars and installer must outlive every view and retiring callback.

Native State owns the only Desktop and Registry. Body input resolves native
WindowId to its live Registry ViewId; promoted panel/popup/title/resize rectangles
route to the shell view. Pointer capture keeps a held gesture on its original
view. Wheel deltas and modifier/key state survive this route. Native state borrows
end before any engine call, JS allocation, pump, callback, destructor or yield.
The existing primary browser dispatch remains unchanged. Generic view commands
use the ordinary PageClient event queue and upstream event-loop scheduling.

Shell and browser paints use the existing SurfacePool publication/reader lease
path. Shell activation snapshots any boot direct scanout image, then disables
direct scanout while retained composition is needed. LibWeb's opaque canvas is
masked using Image.region metadata, excluding each visible native body after
actual Desktop z ordering and promoted UI exceptions. No browser pixel is
rewritten. Oversized padded backing stores are cropped to the current viewport
without copies; undersized stores wait for a valid repaint. Output mode changes
reallocate the output and force full damage through the existing owner route.

Close is a staged owner operation. The client stops input, timers and publication
before destroying its traversable, and remains rooted while retirement is pending.
A weak Navigable is observed after a full GC collection; its embedded
RenderingThread destructor joins the producer. A FIFO owner task barrier then
runs after already queued presentation callbacks before reporting stopped(id).
Only after that proof may native policy revoke Registry/surface ownership and
forget the proof. A false stopped result is pending, never permission to destroy.
Queue rejection destroys the rejected barrier capture under the native mask,
outside State/Desktop borrows, and retirement retries. Failed initialization
consumes its engine identity and uses the same retiring root path. Actual guest
close/drain and startup-failure regression acceptance remain open.

The kernel bridge has17 exact unsafe tokens: exported C entry attributes,
borrowed bounded region descriptors, static engine declarations, owner-only
engine calls and ownership transfer/destruction of retirement tasks. The same
owner, mask and no-reentry requirements as ADR0065 apply. These are native
language/lifetime contracts, not security boundaries.

ARM tests on spark-2 cover retained masks, z order, promoted occlusion, padded
BGRA images, resize cropping and generic per-view input. Guest verification uses
real QMP input and screendumps. The diagnostic proof samples64 points per visible
rectangle from retained source and composed output, then independently matches
the screendump. White frames, unregistered occlusion and changed modern palettes
have executable negative controls. It is sparse evidence, not full-raster equality.

Evidence is retained under the dedicated runner's ignored artifacts/shell/:
padded-shell-red.log and padded-shell-green.log (seven output tests),
generic-input-red.log and generic-input-green02.log (sixteen input tests),
oracle-green02.log (two oracle tests), physical-proof02 (rejected padded paints)
and physical-proof03 (fresh populated browser plus physically opened menu).
The joint menu run replays immutable run1793402023849462646-3812467 /
aarch64-browser-gpu-1793402051715035879-3812467. Physical title move and corner
resize also pass in physical-gesture02 using immutable
run1793402089493177693-3826560 / aarch64-browser-gpu-1793402117834450725-3826560
with scripts/test-shell.py. The gate requires source/scanout proofs emitted after
each actual native geometry setter, and the resized capture was inspected.

The current NativeBridge metadata is a one-window bootstrap. Browser creation,
closing and navigation methods explicitly return false. The typed Derp launcher
now admits an owned native root request after one-time service initialization;
its actual app-view launch/render gate remains open. Dynamic
metadata, full lifecycle, app installation/usage and combined
media/display qualification remain required. No complete shell claim follows.

Parent review authenticated the gesture guest's ShellView, native bridge, input
and desktop sources against this checkpoint and inspected its resized scanout.
The pinned Navigable owns RenderingThread by value; its destructor joins the
renderer, supporting the retirement contract above without proving the pending
guest close case. Parent ARM checks passed seven output tests, eighteen input
tests, two scanout-oracle tests and all four embedding object compilations.
The input review reproduced generic Busy dropping a queued key; corrected status
mapping retains it, makes resize failure strict and synchronizes native title
focus to keyboard routing outside the Desktop borrow. Raw parent review data is
under ignored target/parallel-arm-integration/shell-embedding-review/.
