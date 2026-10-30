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
  `Content::{Group, Solid, Image}`. Node and Content are Clone, not Copy. Every node may have children. `update` replaces only
  node data, preserving parent and sibling order. No reparenting or cycles.
- `roots`, `children`, `get` expose read-only traversal for external renderers.
  Scene is neither cloneable nor serializable. Borrowing serializes mutations.
- `Renderer::render(&Scene, &mut Frame)` is object safe. `CpuRenderer` redraws
  the retained tree into existing owned storage; nodes survive frame boundaries.
  `CpuRenderer::render_damage` clips rendering to requested rectangles in an
  existing RGBA or BGRA frame, preserving its format, other pixels and padding.
  `composite_damage` instead paints source-over without clearing the base pixels,
  for chrome in an exclusively writable browser surface. Both methods partition
  the clipped damage union into disjoint regions, avoiding repeated blending.
  Empty damage is a no-op; removed overlays require restoration by the caller.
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

`Frame::freeze(self) -> Result<Image>` consumes owned pixels without copying their
allocation. Every visible RGB channel must be <= alpha, or freezing returns
`Error::InvalidPremultipliedPixel` (and drops the consumed frame). Padding is
preserved but neither validated nor painted. Zero extents are valid. `Image`
privately shares ownership through Arc and exposes only `width`, `height`,
`stride`, `format`, and immutable `bytes`. No mutable storage can escape after
freezing. Image/Node clones share pixels; the final clone's drop releases them.

To submit an owned browser frame or rasterized text surface, fill a Frame with
premultiplied RGBA, freeze it, and insert/update `Node { content:
Content::Image(image), ..Node::group() }`. Image content paints at exact native
size with the same translation, clips and order as solids. It uses the source's
stride and blends its already-premultiplied channels directly, without applying
alpha twice. No scaling or color conversion is performed. Producers must convert
other formats before freezing and supply a new owned Frame for replacements.
See [ADR0042](../../adr/0042-retained-immutable-images.md). Focus, hit testing, window policy, layout, fonts,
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

## Immutable image verification (2026-10-26)

In isolated Spark3 tree `/home/crab/Projects/AluminOS-runs/bitmap.Bz65z6O5`, an
x86 `no_std` library API probe first failed for missing `freeze` and `Image`, then
passed after implementation. `cargo +nightly-2026-10-26 build -p aluminos-scene
-p aluminos-desktop --lib --target x86_64-unknown-none -j 8` passed.

New exact-pixel and ownership tests are present but **not executed**: this task
permits only x86 library targets and disallows ARM, QEMU and local tests. Spark3
is ARM-hosted. The older evidence above applies only to the original scene tests;
it is not a passing result for the new tests. No guest/browser acceptance is
claimed. Source review is required before parent guest integration.

`Image::region(x,y,width,height)` creates a zero-copy immutable view with the
parent row stride. Its byte span ends at the final visible pixel; it need not
include padding after the last row. Readers of visible pixels must use width
and stride, not assume `bytes().len() == height*stride`. Any region retains the
whole allocation and excludes SurfacePool writes. Partial regions cannot be
thawed into Frames. The full Image remains the scanout backing owner.
