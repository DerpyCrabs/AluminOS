# Retained scene foundation

`aluminos-scene` is a dependency-free `no_std` + `alloc` library with forbidden
unsafe code and no architecture conditionals. It owns geometry for the native
single-address-space desktop; it does not start a service or present a display.
Runtime wiring remains gated on component unwind/recovery acceptance.

## API and ownership

- `Scene::insert(parent, Node)` returns an opaque `NodeId`; `get`, `update` and
  recursive `remove` reject deleted IDs. IDs increase monotonically and never
  wrap or reuse slots. Removal reclaims entries, not the identity counter.
- IDs are scoped to one Scene's lifetime, **not globally unique or security
  capabilities**. The eventual system facade must route app calls to the right
  scene, enforce ownership and revoke app resources. Apps do not own graph
  pointers. Do not expose unrestricted `&mut Scene` as an app permission boundary.
- `Node` contains parent-relative integer position, optional local clip and
  `Content::{Group, Solid}`. Every node may have children. `update` replaces only
  node data, preserving parent and sibling order. No reparenting or cycles.
- `roots`, `children`, `get` expose read-only traversal for external renderers.
  Scene is neither cloneable nor serializable. Borrowing serializes mutations.
- `Renderer::render(&Scene, &mut Frame)` is object safe. `CpuRenderer` redraws
  the retained tree into existing owned storage; nodes survive frame boundaries.
  `Frame::new(width, height, stride_bytes)` checks geometry and reservation;
  its accessors expose size, stride, format and bytes to render/display adapters.

Paint order is depth first: a node, then its children in insertion order. Later
sibling subtrees paint above earlier ones. Clips intersect through all ancestors;
content bounds do not implicitly clip children. Rectangles are half-open, zero
extent is empty, and negative positions are valid. CPU coordinates accumulate
with saturating i64 arithmetic, then intersect the frame before indexing. There
is no recursion in traversal or removal. Traversal uses temporary vector storage;
this is not an allocation-free rendering claim. Map/vector allocations other than
Frame storage follow the normal allocator failure policy, as in the RAM filesystem.

## Pixels

`Color` inputs are straight RGBA8. The sole output format is explicit byte-order
RGBA8 **premultiplied alpha**, independent of host endianness. Numeric channels
are treated as linear; no gamma/color-space conversion occurs. Each render clears
all bytes (including stride padding) to transparent black. Source-over uses
`src_p = (src * alpha + 127) / 255`, then
`out = src_p + (dst * (255 - alpha) + 127) / 255`; alpha uses the same latter
equation with `src_p = alpha`. Fully transparent input changes nothing; opaque
input replaces the destination. Output storage/geometry are reused unchanged.
The eventual scanout adapter must handle device format and compositing against an
opaque background; this Frame is not an MMIO framebuffer.

Groups and rectangles suffice for a background and overlapping window panels.
Owned images and text are deferred until their first consumer, through the
non-exhaustive Content enum. Focus, hit testing, window policy, layout, fonts,
shaping, IME, damage tracking, GPU resources and presentation are not implemented.
The renderer trait permits independent backends today; a GPU-native presentation
path may later need an additional target/submission interface rather than forcing
readback into this CPU Frame. No daemon, Wayland or app protocol is introduced.

## Focused evidence (2026-10-26)

Tests were written before the API: the first Spark2 test run failed with missing
types. After implementation, all five integration tests passed on Spark2 and the
library built for both `x86_64-unknown-none` and `aarch64-unknown-none`. Tests cover
retention/mutation, subtree deletion/stale IDs, nested clipping, tree paint order,
negative/extreme coordinates, exact alpha pixels, padding, geometry validation,
frame allocation reuse and an external implementation of `dyn Renderer`.

Run in an isolated Spark2/3 directory, independent of parent workspace changes:

```sh
rsync -r ui/scene/ spark-2:/tmp/aluminos-scene-UNIQUE/
ssh spark-2 'cd /tmp/aluminos-scene-UNIQUE && ~/.cargo/bin/cargo +nightly test --offline && ~/.cargo/bin/cargo +nightly build --offline --lib --target x86_64-unknown-none && ~/.cargo/bin/cargo +nightly build --offline --lib --target aarch64-unknown-none'
```

No local builds, Spark1 execution, QEMU, screenshots, guest-display evidence or
performance claims. Parent workspace, allocator/policy and display integration
are separate work.
