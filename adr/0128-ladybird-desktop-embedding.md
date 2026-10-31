# Ladybird desktop embedding and retained UI composition

Status: scoped composition, retirement and display-mode milestones reviewed.
The form-control input checkpoint has scoped parent review; complete browser
chrome/lifecycle and app workflows remain open. Single process, address space
and privilege level are unchanged.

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

The kernel bridge has21 exact unsafe tokens: exported C entry attributes,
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

Initial embedding metadata was a one-window bootstrap with unsupported browser
operations. Native snapshots now use actual Registry/Desktop stack state;
application launch and retirement have separate reviewed milestones. This input
checkpoint additionally exercises an ordinary new browser and real close.
Navigation/history and primary close still explicitly reject. Complete browser
chrome and application workflows remain required; there is no full shell claim.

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


The UI PageClient now adapts the pinned NativeView InteractionState through the
same system Interaction session, clipboard and IME; it creates no second service.
Seat transitions explicitly deactivate the old view before activating the new.
Native composition metadata preserves intentional shell editing, while successful
window creation uses explicit native activation. Additional ordinary browsers
have no privileged installer/profile. Their close uses the same real renderer
join/FIFO proof before Registry removal; the primary singleton remains unchanged.

The UI embedding routes exactly the existing host notification symbols
`_ZN15AluminOSBrowser26notify_native_focus_changeERN3Web3DOM8DocumentE` and
`_ZN15AluminOSBrowser28notify_native_control_changeERN3Web4HTML32FormAssociatedTextControlElementE`.
Exact PageClient pointer equality in live/retired rooted UI views proves ownership.
Live UI notifications use its adapter; retired UI notifications are ignored only
after explicit Blur. Every other/primary callback forwards to its original
`__real` implementation exactly once. No LibWeb editing, conversion, selection,
scheduling or GC algorithm is replaced.

UI key admission0 adopts one scalar command with monotonic token/document ID;
Busy12 is strictly before mutation/enqueue. The host-owned HTML UserInteraction
task revalidates live identity and document eligibility, then uses the same
Interaction service. Its ACK is queued behind the ordinary input event and
normal checkpoint. Later pointer/key/focus/resize commands cannot race this owned
transaction. Close revokes the token; tasks/ACKs retain no Document/Realm/client
roots. Existing16ms refresh may retry an already-owned Busy command, but adds no
heartbeat or manual checkpoint. Snapshot and shell viewport revision negotiation
retry Busy rather than advance a lost revision. Raw upstream input fallback
retains its scalar/modifier encoding.

`ALUMINOS_SHELL_INPUT=1` admits only explicit ARM BrowserGpu with shell enabled,
no other URL diagnostic. It selects `/shell-input` in frozen source/argv and a
finite callback probe. The ordinary Browser/Audio/combined profiles are unchanged.
The probe sends real host focus/control notifications after a real UI view close,
with a call-local Document root released before the normal collection; it checks
retired routing only, never pretends those notifications arose spontaneously.
Normal teardown still requires collection, renderer join and FIFO barrier.

ARM actual normal-input63 covers primary/UI revision roundtrip vetoes, real
café edit/copy/paste across views, native preedit overlay, semantic Chinese commit
and clipboard transfer, late-notification ignore, real close/join/FIFO, and resumed
primary input. Both omitted-primary-forward and omitted-UI-route actual guests
fail their corresponding revision oracle. This accepts textarea integration only;
CJK font fallback/glyphs, contenteditable and primary close,
resize-inflight, title usability at small modes and normal app lazy-editor readiness
remain separate requirements. No full input or shell completion follows.

A successful native activation of the privileged desktop UI2 may publicly focus
its existing enabled launcher button only when its owned fully-active Document
has a disconnected focused area. Public unfocusing cannot repair the observed
disabled detached button (its focusable-area guard returns); viewport focusing
also leaves the common Document focus chain unchanged. Connected editor/button
focus, every ordinary/primary page and stale-session/Busy rejection are preserved.
Actual stateful D8 omission/repair and connected-guard-removal ARM controls are
recorded in the embedding README. The explicit shell-input feature alone carries
finite post-ACK connected-focus API assertions; it adds no engine checkpoint,
heartbeat, private focus assignment or new Interaction service.

Native frame placement now reserves40px for the panel, independently of frontend
refresh. Reflow keeps complete titles within the remaining output and fits saved
geometry on reopen. The shared fit_window helper returns explicit geometry for
producer construction; it never silently changes factory extents. Native bounds
admission uses the same policy before mutation. At640x480 a full native frame is
640x440 at y40 and its positive content viewport is640x404. The overlay itself
remains full-output, and retained surfaces/callback ownership are unchanged.
ARM layout68 qualifies actual resized Library title/X, real close/join/FIFO, a
fresh populated608px responsive library window and second physical X, then live
shell input. Media, keyboard close, normal lazy-editor and full input remain open.

A physical mode can be valid for the display driver but too small for the shell's
40px panel,36px title and positive body. The owner therefore suspends unsupported
shell geometry without modifying hardware admission: logical geometry/retained
leases remain coherent, incompatible presentation/cursor stop, reports drain,
and native releases finish while normal engine/services/GC/retirement progress.
Recovery to even the identical last-supported dimensions resets pointer/capture,
keeps Busy cleanup releases, fully invalidates and negotiates all live producers.
The mode77 actual ARM64px/recovery/edit/close/fresh-view gate and mutation controls
are recorded in the README. This accepts that scoped recovery, not every possible
hardware mode, general performance or full shell/media completion.


Browser navigation tasks own bounded UTF-8 URL bytes plus AppWindowId/ViewId,
revalidate the same live ordinary identity after leaving the native borrow, and
invoke the original primary entry or public Page load/traverse/reload methods.
Application bindings/profiles are never installed through URL navigation.
Diagnostic current-document observation is read-only and does not drive UI
revision/events or scheduling. The navigation84 actual ARM HTTP/document/visible
response/input/retirement gate distinguishes fresh reloads from legal cached
history restoration, with omission/marker/ordering controls. Primary close and
inflight resize remain separate obligations; no browser algorithm is wrapped.
