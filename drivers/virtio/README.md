# Native modern virtio input core

`aluminos-virtio` and `aluminos-input` are `no_std`, allocation-free libraries.
Parent integration adds them to the workspace; this change does not modify it.
No architecture selectors, platform addresses, guest-specific branches, IRQ
registration, network driver or block driver are present.

## Frozen adapter boundary

Implement the unsafe `Transport` and `QueueMemory` contracts in `src/lib.rs`.
Construct `input::Driver::<Backend, 64>::initialize(backend, reset_poll_limit)`.
Use `aluminos_input::InputSource::{capabilities,poll,set_led}`. Poll accepts a
finite event budget and an `InputSink`; callbacks contain complete native updates.
A budget can split a report across polls; the driver retains that partial report.
`SYN_DROPPED` or the fixed 64-event report capacity emits `Resynchronize` at the
next report. A fatal transport/protocol error emits it immediately (or at the
next poll if the failure occurred during `set_led`). The consumer must clear its
held keys/buttons and invalidate partial pointer state. Reinitialize after errors.

Key events contain semantic modifiers/navigation or unshifted US physical labels;
they are not text. Parent maps those into `services/interaction`, preserving
Pressed/Released/Repeat rather than inventing key presses or text here. Unsupported
keys/events are ignored. Absolute X/Y positions are independently clamped and
normalized to 0..65535 using signed 64-bit arithmetic. Screen scaling is a consumer
responsibility. Both absolute bounds must be advertised for pointer capability.

## Mapping to actual kernel APIs inspected 2026-10-26

- `pci_device::Device` is exclusive and not Clone; use `config_read`, `bar`,
  `enable_memory`. Retain the actual Device and bounded Bar handles. `Bar`
  offers read8/16/32/64 and write8/16/32/64; no raw MMIO pointer is needed.
- `dma::Domain::admit(&Device, Platform)` authenticates the requester. Its
  `map_owned(Pages, Direction::Bidirectional, mask)` returns a `CpuBuffer`.
  Initialize **all** bytes to zero through `as_bytes_mut`, then consume it with
  `publish()`. Return only the resulting `DeviceBuffer::address().get()` from
  QueueMemory::address. Neither CPU pointers nor physical page numbers are DMA
  authority. Allocate at least Layout::bytes with 16-byte DMA base alignment.
- `DeviceBuffer` retains pages with ManuallyDrop, exposes no shared bytes, and
  already has `read_u16`, `write_u16`, `before_doorbell`, `reclaim_quiesced`.
  QueueMemory uses U16 and U32; a U32 can be composed of two ordered U16 accesses
  for fields whose protocol ownership has transferred (no atomic U32 assumption).
  Alternatively the parent may add suitably bounded scalar methods. Queue memory
  never needs U8. MMIO config does need U8/U16/U32.
- `QueueMemory::publish/acquire/before_doorbell` must use the actual architecture
  DMA ordering implementation. The core orders payload/descriptors/ring entry,
  publishes, writes avail.idx, then invokes before_doorbell before MMIO queue
  enable and notification. It reads used.idx, acquires, validates distance/ID/
  length, then reads the completed payload. No CPU references cross publication.
- `Transport::enable_dma` is a real native bus-master admission operation. The
  inspected Device API exposes enable_memory but **not** enable_bus_master; the
  parent must supply this admitted operation. Do not return fake success or write
  arbitrary config through numeric PCI identifiers.
- Backend owns/retains the actual Device, Domain and all queue pages, including
  allocations whose publication failed. Borrowed adapters require permanently
  retained/pinned backing owners: ManuallyDrop of a reference does not retain its
  referent. Do not build a self-referential owner using lifetime transmutation.

## Lifetime and reset

Backend and each published memory owner are wrapped in ManuallyDrop immediately.
Drop and every error path retain hardware-visible owners; there is no automatic
free on initialization failure. Initial errors are deliberately fail-closed leaks,
not recoverable ownership returns. Runtime shutdown is finite and returns the
whole driver on timeout. A successful shutdown produces `Quiesced`, recording a
whole-device status-zero observation. It exposes no operation that restarts DMA.

Only unsafe `Quiesced::into_parts` extracts backend/eventq/statusq owners. Caller
must prove this exact device reset quiesces DMA and cannot be concurrently undone,
then use native `DeviceBuffer::reclaim_quiesced` before releasing domain/device.
A used entry or all buffers completed does not prove queue-ring quiescence.
Do not infer quiescence from FAILED, disabled interrupts, timeout, or driver drop.

## Verification

See `evidence/README.md`. Host device models exercise actual queue descriptors,
available/used ring writes, MMIO negotiation and complete input reports. They do
not establish real PCI, DMA, interrupt or guest input success. Parent owns the
native Rust bridge and genuine QMP typing/pointer execution on both guests.

Primary source: [OASIS Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html),
§§2.1, 2.4, 2.7, 3.1, 4.1 and 5.8. Linux input numeric code translation remains
private to `input.rs`; there is no evdev/POSIX-exported API.
