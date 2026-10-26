# ADR-0010: System-owned retained desktop scene

Status: accepted as an ordinary library foundation only. Runtime integration is
blocked until the component unwind/recovery gate is resolved; not desktop or M1
acceptance.

The native AluminOS UI starts with `ui/scene` (`aluminos-scene`), a dependency-free
`no_std` + `alloc` crate forbidding unsafe code. The system owns a retained tree;
apps will submit typed mutations through a policy facade and hold opaque IDs,
not own scene pointers or exchange daemon/protocol messages. Single address space
does not itself enforce app ownership or recovery: that facade, quotas and app
teardown remain future integration responsibilities.

Scene entries are owned in a map, with monotonic scene-local IDs. Deletion drops
the entire subtree and IDs are never recycled or wrapped. Cross-scene routing is
the caller's responsibility; IDs are not capabilities. Nodes contain a relative
position, local clip and group/solid-rectangle content. Update retains identity
and tree order. Read-only root/child/node access supports independent renderers.
Paint order is depth first, later sibling subtrees above earlier ones. Inherited
clips intersect with local clips; all pixel writes intersect the output bounds.

An object-safe Renderer trait separates scene ownership from rasterization.
CpuRenderer replaces pixels in a reusable owned Frame with explicit dimensions,
byte stride and premultiplied RGBA8 format. Source colors are straight RGBA8;
integer rounded source-over and padding/clear semantics are specified in the
crate README. The Frame is ordinary memory, not a device framebuffer. Presentation
and device formats belong behind a future real display adapter. A future GPU
backend can consume the same graph; native GPU submission may extend the target
interface instead of requiring CPU readback.

This deliberately small implementation supports a desktop background and window
panels. It does not implement window management, input, layout, text shaping/IME,
images, GPU commands or runtime components. Non-exhaustive content leaves room
for owned images and text when a real consumer defines their requirements.
Full redraw and temporary traversal storage are intentional initial choices,
without performance claims. Scene allocations follow ordinary allocator policy;
Frame validates size arithmetic and reports reservation failure.

Five focused red-first tests and both freestanding library builds passed in an
isolated Spark2 directory. Evidence covers retained changes, stale-ID rejection,
subtree removal, exact clipping/order/alpha pixels, frame reuse and backend
substitution. No runtime wiring, QEMU or screenshots are part of this decision;
real display integration and component recovery need separate evidence.
