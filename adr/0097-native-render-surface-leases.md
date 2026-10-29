# ADR 0097: native render surface leases

Performance follow-up (2026-10-29): the OS `Frame` now retains a private fact
that its visible pixels are premultiplied after zero construction, successful
freeze validation or complete CpuRenderer composition. Every mutable byte
borrow revokes that fact before exposing bytes; composition revokes it before
starting and restores it only on completion. Display presentation still checks
geometry/format and requires validated pixels before any framebuffer write,
but can reuse this exclusive-construction proof instead of scanning a composed
frame again. Immutable Image validation, reader leases, surface retirement and
volatile framebuffer publication remain enforced. The cached fact is excluded
from Frame pixel equality. This is a subsequent OS performance change, not a
relaxation of the original surface-lease admission rules.

Status: implemented and independently reviewed. ARM guest rendering, resize,
Google form search/post-load scrolling and complete Speedometer2.0 execution
verified in tests/native-architecture/evidence/. No speedup is claimed.

Ladybird, the desktop and native services already share one address space. The
old presentation ABI cloned a Gfx bitmap, copied and converted that snapshot into
an immutable scene Image, then composed it. Those copies were an ownership
mechanism, not an actual IPC boundary.

The scene now owns reusable CPU surfaces. SurfacePool has two explicit phases:
published immutable Image and exclusive writable Frame. A writer can begin only
when all independently retained Images have been dropped. A failed transition
preserves storage. IDs never reuse within their pool. Release removes the pool
owner while existing readers retain their allocation. BGRA is an explicit native
pixel format, interpreted by the compositor rather than converted at import.
The ordinary scene crate remains entirely safe Rust.

The trusted composition root lends raw write pointers to the native C++ adapter.
Creation binds a surface to an admitted view, a monotonic handle and a stable
producer identity. The identity is never dereferenced. A write is bound to the
current authenticated cooperative thread. Finish requires that same writer,
completed CPU rasterization and no outstanding foreign access to the bytes.
Only then does validation and immutable publication occur. Presentation is
owner-only and retains the same Image directly in the desktop. All registry,
allocation and scene mutation uses the existing native IRQ/allocator mask; no
callback or yield occurs while a Rust borrow is held. This is not SMP support.

Persistent Gfx wrappers retain identity and allocation lifetime, not permission
to access pixels. Each paint wraps the newly issued pointer in temporary Gfx and
Skia objects; those objects are destroyed before finish. The adapted renderer
never rasterizes through the persistent wrappers. Publication uses only the
registered allocation address as identity, never imports a foreign slice. The
native CPU configuration has no asynchronous GPU access. The adapter must not
retain a snapshot of the writable target beyond the interval.

The renderer allows one outstanding presentation. Acknowledgement occurs after
the UI has replaced its previous Image. Thus the two alternating stores have
an explicit retirement point; acquiring a retained store fails rather than
silently mutating the displayed frame. Resize retains old allocation owners
until their producer wrappers and any UI Images are gone. The existing legacy
snapshot ABI remains for the preserved x86 derivative. Only the new pinned ARM
closure selects ALUMINOS_NATIVE_SURFACES.

This changes resource ownership and data flow. It does not change layout,
raster algorithms, GC policy, benchmark code, JavaScript task ordering, timer
policy, or networking. CPU composition and display scanout remain subsystem
implementations, not claims of zero-copy scanout. Temporary wrapper creation
and pixel validation are deliberately retained; optimizing them is outside this
architectural task.

## Backing-store replacement retirement (Goal 1b, 2026-10-29)

Exact navigation qualification exposed an exception to the acknowledgement
assumption above. The frozen NativeView replaces its bitmap IDs immediately;
an already queued paint for an old ID then calls ready_to_paint without presenting.
RenderingThread can have drained its commands before waiting for that acknowledgement,
so it next requests the still-displayed old store. The retained-reader guard
correctly rejects this. The diagnostic spark-3 trace shows old store 1 presented,
store 2 finished after navigation without presentation, new stores allocated,
then old store 1 requested and rejected with RetainedReaders.

The OS retires its displayed application allocation when replacement stores are
created on the owner. Desktop snapshots the immutable content into independently
owned storage, preserving dimensions, stride, format and pixels, before dropping
the scene's old Image. An owner-local State flag avoids a second copy for the
other member of the pair. Ordinary presentation sets this flag and continues to
transfer the original Image directly. No frame is presented by this transition,
no foreign code runs under the State borrow, and no writer bypasses SurfacePool's
exclusive admission check. Other retained readers still cause rejection. The
frozen archives and stable producer allocation addresses are unchanged.

Creation runs on the owner before the adapter replaces its bitmap IDs. Therefore
an obsolete-ID callback acknowledgement that admits reuse follows this reader
retirement. An acknowledgement before replacement instead follows ordinary
presentation, which already replaces the prior Image. The copy never authorizes
a writer while another reader remains.

This deliberately adds a copy at backing-store replacement, not at each paint.
The focused desktop test verifies identical composed pixels after mutation of
the retired source, same-address source reuse, and continued rejection for a
normally presented new source. The42 subsequent native page-load attempts on
spark-3 did not reproduce the surface failure; two ordinary Google resource
connection failures were rejected by visual review. The final480-step native4
Speedometer control completes31.02runs/min. The original failed trial is retained
separately from the [final comparison](../tests/runtime-performance/page-load/COMPARISON.md).


The8GiB guest exposed two resource prerequisites, retained separately from
successful corrections: the table verifier's existing P*512 covered-page bound
needed an8192-page configured arena, and native UI heap live usage reached
44,609,088bytes during initial old/new surface overlap, exceeding the previous
41,943,040-byte total. The diagnostic browser profile now publishes a128MiB
owned heap growth region (136MiB total). No allocator/search/mapping algorithm
was changed. These capacities are not a performance result.
