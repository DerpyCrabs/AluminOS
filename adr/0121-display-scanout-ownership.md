# ADR 0121: retained display scanout ownership

Status: proposed; Goal 3 implementation and independent review are incomplete.
Shared display conformance, tested direct-path zero-copy evidence and a
200-event native/Linux4 latency table now exist. Full acceptance remains open;
see tests/virtio-gpu/STATUS.md and tests/input-latency/RESULTS.md.

## Decision

Extend the existing driver-level DisplayOutput boundary rather than selecting
ramfb or virtio in the desktop. Geometry, damage, presentation completion and
copy accounting belong to that boundary. Hardware discovery and DMA admission
remain in the composition root and existing architecture adapters.

The virtio 1.2 2D implementation uses the modern PCI transport, control queue
request/response descriptor chains, explicit little-endian fields and fenced
commands. VERSION_1 is required; VIRGL, blob resources, packed rings and optional
queue features are not needed. The existing input and network queue paths remain
single-descriptor operations. Chain completion is identified by its head, and
used length is bounded by the writable response capacity, not request bytes.
Queue publication failures poison and quarantine storage, as existing drivers do.

Attach backing must refer to DMA mappings of the original retained Image's
pages. It must not obtain addresses by casting Image pointers or allocate a
second raster-sized DMA buffer. The trusted mapper must prove those pages and
retain their allocation owner. CPU ownership and device ownership are separate:
completion of a transfer does not detach backing or permit releasing its pages.
Completed detach or an authenticated device reset must precede backing reclamation; unref separately destroys the host resource.

Retain the immutable Image through fenced transfer and flush completion. This
keeps SurfacePool::begin_write's existing retained-reader rejection effective.
A returned used descriptor without the matching fence response is not a GPU
completion proof (virtio 1.2 section 5.7.6.5). Timeouts and malformed responses
must retain owners. No new mutable alias to a published Image is allowed.

For an opaque browser covering the output, select its original allocation as
scanout and skip CPU composition. System chrome must be painted during an
exclusive write phase of the same allocation, before immutable publication;
painting through an Image's shared bytes would violate ADR 0097. Windowed or
otherwise ineligible scenes retain a composition fallback. Damage must include
old and new extents of moved/removed chrome. Buffer alternation requires tracking
which damage has reached each host resource, rather than assuming both resources
contain the last displayed frame.

The ramfb implementation continues to own validated framebuffer stores and
architecture-specific completion barriers. Its CPU copies are counted. Virtio
2D transfers pixels into a host-private resource; the zero-copy claim is confined
to guest raster-to-scanout backing, not absence of host transfer.

## Measurement contract

The requested photon proxy is QEMU's resource_flush trace event. It is a host
software observation, not physical illumination or a vblank guarantee. Record
its exact placement and timestamp clock for the installed QEMU build. Injection
must use that same host clock, with an explicit event correlation rule; unrelated
cursor, animation or background flushes cannot count as the response. Serialize
trials and verify changed output for the textarea and wheel cases. Preserve raw
samples, timeouts and exclusions, plus nearest-rank p50/p99 for 200 accepted
events per event type per system. Guest receipt, paint-complete and flush-issued
boot stamps are diagnostic and must not be subtracted directly from host stamps.

Native and Linux4 trials require recorded matching QEMU, CPU count, RAM,
acceleration, resolution, virtio device and trace configuration. Stock Linux
Ladybird remains unchanged. No throughput score substitutes for these trials.

## References

- [Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html),
  sections 2.7 (split queues), 3.1 (initialization), 4.1 (PCI), 5.7 (GPU).
- ADR 0010, 0011, 0042 and 0097; GOAL invariants I4, I7 and I12.

## Resource ownership implementation boundary

The GPU mapper extension is one new unsafe trait contract in `gpu.rs`.
`SurfaceTransport` certifies that its associated `Backing` holds the original
immutable Image, mapped in this exact requester's DMA domain. Typed DmaAddr
entries must cover exactly the Image bytes in order. This contract, unlike the
safe Backing methods alone, confers mapping authority. Modern exposes only this
constrained mapper operation, not a mutable transport escape.

ScanoutDevice stores backing in ManuallyDrop before resource commands. Failed
create/attach/transfer/scanout/flush/detach/unref retain the mapping and Image,
including when the driver is dropped. Completed fenced detach permits backing destruction; unref separately retires
the host resource. Normal destruction without retirement
intentionally quarantines resources like the existing queue transport. The
mapping may also be dropped before any resource command references its entries.
Native mapping implementation and independent safety review remain pending.

The host simulator adds two unsafe sites: implementing that mapper contract and
minting a simulated DmaAddr that addresses model storage only. These are not
native mapping evidence. Tests exercise real SurfacePool write exclusion and
same-allocation recovery after successful retirement, and every command failure.

## Native mapping implementation (guest verification pending)

The native DMA domain resolves Image bytes through the authentic Host mapping
owner on both architectures. Retained Normal RW intentions supply numeric
physical translation; poisoned owners, holes, device memory and non-RW mappings
are rejected. ARM queries run inside the existing CPU-authenticated mapping
transaction; x86 uses its existing sole-CPU MappingContext. This lookup alone
confers no DMA authority.

Domain::map_image retains the original immutable Image, whose Frame allocation
comes from the native global heap. That heap's boot and growth mappings remain
permanently owned, so an Image cannot outlive its physical mapping. Each entry
is confined to one 4 KiB page, excludes bytes outside the Image, checks both
ends against the retained mapping, and applies the exact same domain translation,
address-width and aperture checks as map_owned. The private domain mints DmaAddr
only after those checks. The associated ImageBacking retains the domain and
uses the architecture's existing coherent DMA publication barrier.

This adds one unsafe DmaAddr mint in the native mapper and one SurfaceTransport
implementation on the existing native virtio Backend. Both require independent
review before ADR acceptance. The mapping layer adds no unsafe sites. Native
compile checks are not proof that a GPU device has been admitted or scanned out.

## Common retained presentation and backing release

The Display trait (also exported under the existing DisplayOutput name) now
accepts an owned Image and damage rectangles, and returns copied-byte accounting.
Legacy borrowed-Frame presentation remains for existing panel callers; GPU uses
an explicitly counted snapshot on that compatibility path. The retained Image
path passes the original allocation to the DMA mapper and reports zero copies.
Ramfb copies only damaged pixels, handling RGBA/BGRA channel order in its stores.
Both native ramfb adapters share the driver-level implementation through a
bounded Framebuffer writer and architecture completion hook.

The GPU Display implementation keeps one host-private 2D resource across paints.
After fenced transfer and flush, it fences DETACH_BACKING and releases its Image
reader. Next paint attaches the new Image's original pages to that same resource;
undamaged host pixels survive. It does not create a fresh empty host resource
for every paint or silently expand partial damage to full-frame transfers.
Initial creation and format replacement require explicit full damage. Any
incomplete detach keeps the Image reader quarantined. Ordinary scene readers
still govern SurfacePool writes independently.

This refines the initial conservative detach-plus-unref retirement text: fenced
detach is sufficient to end guest backing use, while unref controls host-resource
lifetime. Driver drop still quarantines live resources. Mode changes, guest
integration and independent review remain open.

## Stage 1 guest evidence

The explicit `gpu` image case uses a separate exact v2 launch contract with a
GPU-specific EBS-reset premise and token. The pinned EDK2 GPU driver registers
VirtioGpuExitBoot and sets status zero at ExitBootServices. Native admission
checks initial zero and completed PCI_CFG reset before BAR sizing and DMA
admission. The same input/network tokens cannot authorize a GPU function.
The source is retained in the external artifact archive at `reference/firmware-gpu-commands.c.txt` (see tests/virtio-gpu/ARTIFACTS.md); original
firmware provenance remains toolchains/firmware/arm and its existing pins.

GPU GOP is PixelBltOnly and Limine supplies no linear framebuffer in this case.
The first boot failure exposed that assumption; the GPU case now skips boot
framebuffer discovery and pre-native framebuffer drawing. Its native display
is created after ACPI/PCI admission. Ramfb's boot validation remains unchanged.
The desktop panel code consumes only Display, passes retained Images, and
uses the union of old/new panel bounds for the second presentation's damage.

Both GPU panel guests and both framebuffer regression guests passed QMP pixel
checks and exact lifecycle classification. All four screenshots are identical;
see tests/virtio-gpu/STATUS.md for run identities and retained evidence. This
establishes stage 1 implementation checks, not browser zero-copy, latency,
independent design approval or whole-Goal acceptance.

### Exclusive chrome composition support

CpuRenderer can source-over a chrome scene into an exclusively borrowed Frame,
preserving BGRA or RGBA storage. It clips and unions damage into disjoint bands
before painting; overlapping rectangles do not blend translucent chrome twice.
No pixel scratch buffer or base-image copy is used. The original SurfacePool
reader check remains the write gate. The implementation does not authorize
mutation of an Image, and only the display's fenced detach releases its DMA
reader. Removing/moving overlays still requires restoring the underlying base
pixels; native browser integration must supply that policy before acceptance.

### Browser display ownership

The browser State receives an owned `Box<dyn Display>` from the composition root.
Every browser presentation uses that object; neither the browser owner nor its
State tests a driver identity. The firmware implementation is a HostDisplay
adapter that borrows the existing mapping through authenticated Host/table
admission for the duration of each display operation. The GPU implementation
retains its admitted PCI/DMA ownership. GPU browser launch has an explicit
network/display contract; unrelated network images cannot add GPU transport by
feature composition. Current integration still uses the legacy composed Frame
presentation and its counted staging copy, pending direct surface layout work.

### Output allocation and browser body view

Native surface creation may allocate the output geometry while returning the
browser a body pointer, width/height and the output row stride. The registry
checks the visible rectangle and the entire foreign `stride*height` span fit
inside the allocation. It stores that layout for every later writer admission;
the stable producer address remains the body origin. A cropped immutable Image
retains the original Arc and cannot be thawed independently. Thus a retained
body reader excludes writes to the full scanout allocation. The registry can
also return the full Image for DMA admission. No foreign archive is rebuilt.

The existing scene path uses the cropped Image. Its rare replacement snapshot
copies visible rows rather than assuming a trailing full padding row. Direct
scanout integration must retire current body readers before chrome writes, keep
application pixels free of destructive cursor/preedit overlays, and publish
the complete output Image only after the exclusive chrome phase finishes.

### Direct presentation and exact damage

An admitted opaque browser body can be presented from its output-sized pool
allocation. Before system paint, the owner drops its current scene body reader
and temporary readers of that allocation; SurfacePool still enforces exclusion.
The desktop paints only the four regions outside the body into the exclusive
BGRA Frame. The full Image then supplies the driver's original-page DMA mapping,
and synchronous fenced transfer/flush/detach completes before returning.
The body region is retained again in the scene for input and fallback rendering.

The owner retains the previous direct output Image and compares visible bytes
exactly in 32x32 tiles. Adjacent changed tiles on a row become one rectangle.
There are no hash collisions or pixel snapshots in damage detection. The first
presentation, changed geometry/format, or a return from fallback sends full
damage. The previous reader is dropped before admitting a new write to the same
allocation. Failed GPU commands retain their immutable backing as before.

`test-browser-scanout` is a driver-independent maximized-window profile; the
GPU case includes it and a framebuffer case uses the same policy. This avoids
a resize decoration inside application pixels. Direct presentation currently
requires no software cursor/preedit overlap with the body; those cases fall
back to composition to preserve clean retained application pixels. Hardware
cursor support and overlay policy remain required for full Goal 3 acceptance.
The debug display-copy counter is sampled around each direct present and checked
against the backend's reported copied bytes. Fixture keyboard/caret evidence
has zero GPU delta; this is not yet complete Google/wheel acceptance.

## Independent cursor plane

Display exposes optional cursor shape/position operations. The desktop uses the
capability without querying a device type. GPU uploads the 64x64 shape through
fenced control commands, detaches original guest backing after completion, and
retains the host resource. Unfenced cursorq descriptor return only releases queue
storage; it grants no scanout write permission. See SPEC.md for the narrowly
scoped empty cursor-response compatibility handling and its pending review.
Ramfb continues to paint its scene cursor. This removes GPU pointer movement as
an automatic reason to compose an otherwise eligible browser body.

## Backing extent and visible viewport

Ladybird legitimately overallocates backing stores during resizing. Display
accepts an Image at least as large as the output; it presents the top-left output
viewport. The Image still owns its full allocation. GPU resource dimensions
match that allocation's tight pixel stride; SET_SCANOUT dimensions match output.
Transfer/flush damage is validated against the visible viewport, not unused
allocation extents. A resource geometry or format change requires full visible
initialization. Ramfb reads the same visible pixels with the source's real stride.

Native SurfacePool allocation includes browser over-allocation plus the chrome
origin. Scene content is an immutable region clipped to the visible browser body.
System chrome writes only outside that body and inside output geometry. Neither
cropping nor DMA admission copies pixels. Independent review remains required.

## Chrome publication generations

Each SurfacePool entry records the system chrome generation painted into that
allocation. Full-width browser writes preserve chrome rows; partial-width or
offset foreign writes invalidate the generation because their stride span may
overwrite adjacent padding. Failed paint invalidates it too. A matching generation
skips chrome writes and permits exact comparison of an unchanged retained Image.
A changed generation still requires retiring all readers before pool writer
admission. Allocation replacement never inherits a generation from a reused
address. Host tests exercise retained-reader rejection and both stride cases.

## Fallback damage composition

Desktop tracks clipped damage for content tiles, title changes, old/new window
and software-cursor extents, stacking and removal. Image comparison belongs to
the scene layer and is shared with the display boundary. It retains no extra
application reader. The CPU renderer repaints the rectangle union; clean output
pixels are preserved. Native browser fallback freezes its owned output, presents
it with damage, and reclaims that same allocation after completion instead of
copying it into a second scanout frame. Switching back from direct browser
scanout invalidates the stale composition output completely once. Body preedit
remains an existing composition exception; the user explicitly excludes IME from Goal 3.

## Contiguous image-span translation

Native profiling identified repeated mapping admission/translation as roughly
2.3 ms for a 769-entry image in the diagnostic pilot. The mapper may now prove
that the entire nonempty image lies in one retained active Normal/RW intention,
then derive physical page-fragment addresses from that contiguous translation.
The API rejects overflow, boundaries, permissions and spans crossing intentions.
It goes through the same Host admission, shared-mapping transaction and healthy
OwnedTables owner as the existing one-address lookup. It grants numeric
translation only, not DMA authority or allocation lifetime.

The image still retains its original allocation; permanent native heap mappings
cannot be reclaimed while that image exists. DMA aperture/mask/window admission
is still performed for every fragment. An image crossing intentions uses the
existing two-endpoint per-page fallback. Attach backing encoding, fragment order,
flush fences, reader exclusion and failure retention are unchanged. No new unsafe
site, persistent address cache or speculative adjacent-range assumption is added.
The trade-off is an extra failed extent lookup on fragmented allocations, in
exchange for avoiding repeated admission for a provably contiguous image. Host
bounds/fragment/permission tests and the guest pilot are recorded in STATUS.md;
independent architecture review remains required.

## Display layout conformance

Both implementations accept RGBA/BGRA Frames and Images with row padding,
including cropped Images without trailing final-row padding. Virtio 2D requires
a packed stride: legacy Frames copy visible rows into an owned packed frame,
and padded Images use a counted adapter copying only damaged pixels. These
fallbacks do not claim zero copies. The packed browser SurfacePool allocation
continues through the original-page path. Shared conformance tests cover both
formats, packed and padded strides, cropping, and partial/empty/invalid damage.
