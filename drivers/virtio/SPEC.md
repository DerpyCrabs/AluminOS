# Virtio driver specification mapping

Normative source: [Virtual I/O Device (VIRTIO), version 1.2, OASIS CS01,
1 July 2022](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html).
This document records implemented scope, not whole-device conformance.

## Shared transport and queues

- Sections 3.1 and 4.1: modern PCI capabilities, device identity, bounded
  configuration accesses, reset, ACKNOWLEDGE/DRIVER/FEATURES_OK/DRIVER_OK,
  VERSION_1 negotiation, queue geometry and notification offsets (`pci.rs`).
- Section 2.7: split descriptors, available and used rings, little-endian scalar
  access through the transport, publication before available-index update,
  acquisition after reading used index, and platform barrier before doorbell
  (`queue.rs`, `QueueMemory` contract). No packed, indirect, event-index or
  in-order features are negotiated.
- Sections 2.7.5 and 2.7.8: request chains contain a readable descriptor followed
  by a writable descriptor. Only their head is published and may complete. Used
  length counts writable response bytes. Both buffers remain inaccessible while
  live; invalid IDs, lengths, jumps and tail completions poison the queue.
- Partial publication and device failures quarantine allocations and transport
  owners. Only an authenticated completed reset can authorize reclaiming ring
  storage. A completed request alone cannot do so.

## Block I/O

Sections 4.1 and 5.2: modern PCI1042, queue0, VERSION_1 and offered RO/FLUSH.
Capacity is generation-stable and measured in512-byte sectors. Up to four
nonoverlapping requests of at most128 sectors share queue0. Each IN/OUT request
uses a readable header/data descriptor followed by writable data/status; writes
copy caller bytes. The driver requires the head identity, exact used length and
OK status before returning owned data. Publication/acquisition uses the shared
queue barriers. Bounds and RO reject before submission. Faults retain DMA.

FLUSH uses type4, a zero sector field, header-only readable descriptor and one
writable status byte. It is submitted only after all earlier completions have
been acquired and excludes later I/O until completion. Discard, multiqueue and
filesystem-level crash recovery are unimplemented. Native contract and
actual qualification: [block SPEC](../block/SPEC.md), [verification](../block/VERIFICATION.md).

## GPU control path (in progress)

- Sections 5.7.1–5.7.4: modern device ID 16 (PCI 0x1050), controlq 0 and cursorq
  1; 16-byte device configuration; generation-stable num_scanouts validation
  (1–16). VERSION_1 only; no VIRGL, EDID, UUID, blob or context-init features.
- Sections 5.7.6.5 and 5.7.6.7: every control request sets FLAG_FENCE and a
  monotonically increasing nonwrapping 64-bit fence ID; context and ring index
  are zero. Completion requires a correctly sized response, expected response
  type, FENCE flag and exact echoed fence ID. Timeout permanently fails this
  driver instance and retains all queue allocations.
- Section 5.7.6.8: GET_DISPLAY_INFO decodes all sixteen modes, rejecting enabled
  modes beyond num_scanouts and invalid enabled geometry. The query is explicit
  after transport initialization so the output owner controls polling policy.

- Section 5.7.6.8: RESOURCE_CREATE_2D selects RGBA8 (67) or BGRA8 (1)
  directly from Image format; ATTACH_BACKING serializes the admitted original
  Image DMA extents. SET_SCANOUT selects one output. TRANSFER_TO_HOST_2D and
  RESOURCE_FLUSH use validated damage rectangles; transfer offset accounts for
  row stride and x. All rectangles are validated before any command publication.
- The first resource presentation requires full initialization of its visible
  scanout viewport. An oversized resource may retain unused rows/columns;
  SET_SCANOUT selects the top-left output rectangle, and damage remains bounded
  by that rectangle. A viewport change requires full visible initialization. Later presents
  transfer/flush only submitted damage. No-damage presentation of the currently
  selected initialized resource does not issue commands. Tight four-byte pixel
  stride is required because the 2D resource protocol has no stride parameter.
- Retirement disables a selected resource, then fences DETACH_BACKING and UNREF
  before releasing the backing. All command failures retain its immutable Image
  and mappings. The SurfaceTransport safety contract binds backing to the exact
  device domain; raw numeric DMA construction is not exposed by the driver.

The core resource lifecycle is model-tested, including SurfacePool reader
exclusion and failure quarantine. Native Image-page mapping and the common Display implementation are present;
authenticated GPU device admission and guest panel wiring are implemented;
configuration-change handling remains pending. Guest panel scanout and shared host conformance results are recorded in
`tests/virtio-gpu/STATUS.md`; browser and latency acceptance remain pending.
3D commands and EDID are not implemented.

## Cursor plane

- Sections 5.7.6.6, 5.7.6.7 and 5.7.6.10: a 64×64 cursor resource is created,
  attached and transferred on controlq. A completed transfer fence precedes
  UPDATE_CURSOR; a completed detach fence releases the original cursor Image.
  The host resource remains retained for the display's lifetime.
- UPDATE_CURSOR and MOVE_CURSOR use cursorq with the 56-byte request layout.
  Updates are unfenced. Descriptor return permits reusing only request/response
  storage; it never authorizes scanout writes or releases a resource lease.
  A supplied response must be exactly the 24-byte OK_NODATA header.
- Compatibility scope: QEMU 8.2.2's cursor handler returns used length zero
  without a response payload. This empty return is accepted for these unfenced
  cursor commands only. All control commands still require the exact response
  type, length and matching fence. Model tests cover both cursor response forms,
  malformed lengths and failure quarantine. This distinction requires review;
  it is not a claim that an empty response proves rendering completion.
- The Display capability is optional. Ramfb retains the scene cursor; GPU
  cursor movement updates the independent plane without repainting browser
  pixels. No driver identity is queried by the desktop.

## Other existing device cores

`input.rs` implements section 5.8's event/status queues and configuration;
`net.rs` implements section 5.1's modern Ethernet header, MAC feature and bounded
RX/TX queues. Their existing device model suites run alongside GPU tests to
check that the shared queue extension preserves those paths. Their native
admission and interrupt contracts remain in ADRs 0033–0037, 0041, 0046 and
subsequent scoped interrupt reviews.

The common retained Display keeps host pixels across fenced DETACH_BACKING /
ATTACH_BACKING cycles. Guest Image readers are released after completed flush
and detach; unref separately destroys the host resource. The shared conformance
fixture runs against the actual ramfb driver implementation using a bounded
model writer and against the GPU driver using a control-queue/DMA model. It
checks pixels, damage preservation, format handling, invalid-damage atomicity,
reader release and copy reports. This is host conformance, not QEMU evidence.

### Adjacent backing-range encoding

RESOURCE_ATTACH_BACKING still covers the mapper's original Image bytes, in order.
The native mapper authenticates original storage through the retained active
Normal/RW intentions. A single intention may prove the entire nonempty image
span; otherwise translation falls back to page-fragment checks. DMA aperture,
mask and bus-window checks still apply to every page fragment. Encoding
may combine adjacent bus-address ranges when the resulting `virtio_gpu_mem_entry`
length fits u32. It never bridges a gap, reorders fragments, changes a mapping,
or drops the retained Backing. This reduces scatter-list command words for
contiguous pages without changing transfer rectangles or completion fences.
The conformance test checks partial edge pages, a gap and reverse address order,
including reader exclusion through retirement.

### Input MSI-X notification setup (driver layer)

The input queue pair now shares the existing guarded PCI MSI-X assignment
mechanism with networking. Virtio 1.2 §4.1.5.1.2 requires readback of each queue
and configuration vector before activation. A failed prepare, assignment or
activation poisons the input driver, retains queue memory and schedules input
resynchronization. Under MSI-X the legacy ISR is not read; generation changes
still invalidate the retained input configuration (§4.1.4.5.2, §4.1.5.5).
`prepare_wait` arms both queues and rechecks used indexes without consuming
reports, or suppresses notifications under backpressure. Its result alone is
not a lost-wake proof: native owner registration must also observe the IRQ epoch.
Native input IRQ routing/owner wakeup is not yet connected.

## Display layout adapter

The common Display contract accepts padded RGBA/BGRA Frames and Images.
Virtio 2D resources have an implicit packed stride, so padded Images copy only
damaged visible pixels into packed backing, with every copied byte reported.
Legacy Frame presentation similarly packs visible rows. Cropped Image spans
need not include padding after the final row. Packed browser Images retain
their original allocation and zero-copy path; this adapter is not zero-copy.

## Dynamic output modes

Virtio 1.2 §5.7.4.1–2: events_read is read-only; only bit 0 DISPLAY is written
into events_clear. Clear precedes fenced GET_DISPLAY_INFO (§5.7.6.5) so events
during that query survive. Unknown event bits are preserved. Failure is sticky
and retains queue/backing ownership. Enabled selected-scanout geometry changes
require full repaint before incremental presentation; unchanged events do not
reallocate. Disabled output preserves the last valid viewport (ADR0123).
Reconnection reports a new output generation even when dimensions match the
last viewport. It invalidates initialized scanout contents, requiring full
damage and a fenced SET_SCANOUT; it never discards the resource retirement
ledger or releases backing based on a display event.
The first poll also queries the initial GPU preference when no event is pending:
QEMU initializes its requested extent without raising DISPLAY. That discovery
uses the normal typed consumer/full-repaint path, preserving safe boot geometry
until the consumer handles it. An initially disabled output keeps that fallback.
The fixed-output Display default does no device work. Subsequent no-event GPU
polls perform scalar status/events reads and issue no control command.

## Exact damage strips

Consecutive horizontally or vertically adjacent rectangles with matching cross
extent are merged into their exact union before TRANSFER_TO_HOST_2D and FLUSH
(§5.7.6.2). No gap/overlap is added, no pixel changes ownership and every command
still completes its matching fence before returning. Input damage is fully
validated before merging. Linear traversal uses no scratch allocation.

## Sound playback (virtio 1.2 §5.14)

Device ID 25 (PCI1059). Negotiate VERSION_1 only, no shared-memory or event
features. Configure control/event/TX/RX queues, each with two retained descriptors;
only control and output TX currently submit requests. Query generation-stable
stream count and PCM_INFO (§5.14.6.6.2), select an output advertising S16 stereo
48000Hz. SET_PARAMS uses 1920-byte periods, 7680-byte buffer, no optional features.
PREPARE/START/STOP/RELEASE follow §5.14.6.6.1's state transitions.

§5.14.6.8: TX includes stream ID and exactly480 stereo frames; response includes
status and latency_bytes. Successful descriptor completion retires the copied
DMA bytes; no audible presentation-time guarantee is made. Every publication
uses the existing real DMA/MMIO barrier hooks; used indexes acquire before
payload reads. Exact writable completion lengths and OK status are mandatory.
Timeout, short/error responses and transport faults poison the driver and retain
all transport/queue owners. A malformed caller period returns before publication.

Only playback is implemented. Jacks, channel maps, capture, PCM notifications,
rate conversion, mixing and browser decoder integration remain separate work.
The native Playback trait is the direct-call consumer boundary; no native fd,
ALSA API, daemon or socket transport is added.

QEMU8.2 reports a short used length for PCM_INFO despite writing the full info.
The private audio-only QEMU patch reports the actual written size; the driver
continues rejecting short completions. Distro and existing network/GPU pins stay
unchanged. The ARM diagnostic freezes a separate audio launch and requires a
host WAV capture with real PCM, not only a guest success marker.

Sound nonblocking TX retains exactly one outstanding DMA period. Busy performs
no publication, no buffer write and no wait. poll_period performs one used-index
acquisition; no completion leaves the period live. Successful exact8-byte PCM
status clears pending and reports480frames plus the device latency hint. RELEASE
rejects pending TX, including after STOP. Device failure keeps pending storage
quarantined. The compatibility blocking method is for the platform diagnostic;
engine owners must use the queued interface with a scheduled audio consumer.
