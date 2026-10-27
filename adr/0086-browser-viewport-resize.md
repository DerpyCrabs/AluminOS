# ADR0086 — Connect system resizing to the real Ladybird viewport

Status: implemented; focused checks and the complete actual x86 guest pass.
Actual result is recorded in
[the evidence report](../tests/browser-resize/README.md). Independent review
remains pending. No new unsafe sites or C++ archive changes.

## Ownership and ordering

The browser window opts into ADR0085 resizing. `Desktop::pointer_capture()` lets
its native seat distinguish system title/corner gestures from application input.
The seat suppresses primary down/up and motion for system capture, sends leave
when needed, and retains ordinary application button-release behavior. Body
hit-testing uses current bounds rather than the old fixed 960×668 viewport.

A complete pointer report first updates desktop geometry. A changed size queues
an owned scalar `Resize { width, height }` before any following app pointer event.
The existing single-delivery queue invokes the already-linked genuine
`aluminos_browser_entry_v1_resize` outside every desktop/Host/input borrow and IRQ
mask. The C++ implementation updates window size and top-level viewport, then
schedules rendering. Resize rejection is a geometry failure, not an ordinary
rejected text edit: it must not silently leave two coordinate systems active.

No new foreign-call mechanism is introduced. The existing extern declaration
block and dispatch safety block cover the added exact `uint32_t,uint32_t` call.
No C++ ABI, archive pin, owner identity, queue capacity or mask contract changes.

Native preedit layout/clipping uses current body bounds; a geometry change drops
the cached overlay so the genuine frontend caret snapshot rebuilds it. Existing
immutable images may remain clipped while Ladybird produces the resized surface.
There is no stretching, fabricated page redraw or programmatic DOM input.

## Real acceptance sequence

The existing HTTPS/preedit/café/clipboard sequence remains. Eight additional
physical events drag the corner inward by 120×100 and then restore it. A new
capture barrier occurs between the two gestures. All 46 commands must be
acknowledged in order; the browser clock wrapper accepts precisely that sequence
while retaining the unchanged network continuity gate and 300-second budget.

The real HTTPS page contains a CSS fixed-position badge. JavaScript sets its
color from actual `innerWidth`/`innerHeight`: 840×568 is teal, 960×668 is purple,
and any other viewport is red. The resized capture requires the teal badge at
the new CSS position, correctly exposed desktop outside the new bounds and the
existing exact DOM café-equality indicator. The final capture requires restored
viewport color/position plus both textarea values. Clipping the old image alone
cannot satisfy the resized barrier.

The same single QMP reader/pump owns input, screenshots and acknowledged quit.
The new phase is not a second connection or guest-memory probe. Synthetic peer
and raster tests validate harness behavior but are not counted as guest evidence.

## Focused checks and remaining scope

Spark2 tests cover capture isolation, resize ordering and dynamic hit-testing.
The original test fails before Resize exists; a separate deliberate fixed-width
mutation fails its behavioral assertion and the restored source passes. Existing
routing cases remain green. Host sequence/raster/clock tests and a real HTTPS
fixture test pass. The production Browser command now includes the routing suite
without building ARM targets.

No terminal, launcher, pinyin, arbitrary browser endurance, component restart,
performance or whole-goal acceptance is inferred. Existing finite table/heap
limits and component quarantine behavior remain. The current user instruction
continues to suspend ARM implementation and testing.
