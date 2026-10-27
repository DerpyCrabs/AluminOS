# ADR 0097: native render surface leases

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


The8GiB guest exposed two resource prerequisites, retained separately from
successful corrections: the table verifier's existing P*512 covered-page bound
needed an8192-page configured arena, and native UI heap live usage reached
44,609,088bytes during initial old/new surface overlap, exceeding the previous
41,943,040-byte total. The diagnostic browser profile now publishes a128MiB
owned heap growth region (136MiB total). No allocator/search/mapping algorithm
was changed. These capacities are not a performance result.
