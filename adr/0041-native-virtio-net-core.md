# ADR0041: Native bounded polling virtio-net core

Status: implemented core; focused Spark2 host models and x86 freestanding crate
compilation passed. Firmware handoff, admission, adapter integration and real host
HTTPS acceptance remain parent-owned and are not activated by this change.
Date: 2026-10-26.

## Decision and normative baseline

Reuse `drivers/virtio/src/queue.rs` unchanged. Keep input constructors and behavior.
A closed `pci::DeviceKind` profile selects identity, minimum config size and exact
features; `Modern::discover` remains the input constructor. `discover_device`
adds the explicit profile; `device_read` exposes only bounded config scalar reads.
No arbitrary feature mask or reconstructed DMA/MMIO authority is introduced.

Verified against the primary [VIRTIO 1.2 CS01 specification, 1 July 2022](https://docs.oasis-open.org/virtio/virtio/v1.2/cs01/virtio-v1.2-cs01.html)
on 2026-10-26, §§2.7, 3.1, 4.1.2 and 5.1. Network device 1 maps to modern PCI
`1af4:1041`; input remains `1af4:1052`. This implementation deliberately supports
only those non-transitional IDs. Input requires 136 config bytes, network six.
Network negotiates exactly VERSION_1 and MAC. The modern header is **12 bytes**,
including num_buffers even without MRG_RXBUF. TX num_buffers is zero; RX requires
one. RX buffers hold 1526 bytes; RX used length includes the header, while TX
used length is zero because all TX bytes are device-readable only. The legacy
10-byte header is not used. No offloads, mergeable buffers, multiqueue, control
queue, hash report or interrupt support is negotiated.

## Frozen integration API

`aluminos-net` is a no_std, unsafe-free class boundary:

- `MacAddress([u8; 6])` is the configured Ethernet address.
- `FrameRef::new(&[u8])` validates a borrowed CPU frame of 14–1514 bytes, excluding
  FCS. `bytes()` returns that same borrow. No DMA storage reference escapes.
- `Frame::copy_from(FrameRef)` retains an owned fixed-capacity CPU copy;
  `Frame::as_ref()` borrows its initialized frame bytes.
- `FrameSink::receive(FrameRef)` is a synchronous callback; consumers may copy
  to retain bytes and must not reenter the source.
- `NetworkDevice::{mac_address, transmit, poll}` supplies bounded packet I/O.
  `transmit` copies one frame and returns Busy if TX slots are occupied; success
  means publication, not host delivery. Caller owns checksums and packet content.
  `poll(budget, sink)` consumes at most budget total completions, servicing TX
  reclamation first, then RX. Each queue pass is capped by actual queue size;
  RX checks `FrameSink::can_receive` before consuming a completion. A full sink
  leaves the completed descriptor pending; TX reclamation still proceeds. The
  default sink accepts frames, preserving unbounded/counter sink behavior.
  callers should budget for both queues to avoid RX starvation under continuous
  TX traffic. Poll with zero budget performs no I/O. Errors are typed native
  Device, Protocol, Busy and FrameLength, with no fd/socket/errno translation.

`aluminos_virtio::net::Driver<T, N = 64>::initialize(backend, reset_attempts)` uses
existing Transport and QueueMemory. `shutdown(attempts)` returns either a private
`Quiesced` proof or `(Error, Self)` retaining the failed-reset driver. Its unsafe
`into_parts()` returns backend, RX memory, TX memory, with the same quiescence,
retained-borrow and DeviceBuffer reclamation obligations as input.

Two fixed split queues use one direct descriptor per frame. Each allocation has
1528-byte buffer strides, with RX descriptor length 1526. Payload copies use only
aligned U16 operations; an odd TX tail is zero-padded inside the private stride
but excluded from descriptor length. Odd RX tails read an initialized adjacent
byte inside the completed buffer and copy only the used bytes. Thus native
QueueMemory need not gain U8 support. Device-config U8 reads use the existing
Transport BAR interface, which already supports them for input.

Publication/acquisition, live-buffer exclusion, completion validation, poisoning,
and DMA/MMIO barriers remain the shared queue engine's responsibility. Driver
errors permanently stop service and retain owners. RX copies into bounded CPU
storage before republishing. Drop and partial initialization quarantine backend
and memory; only the existing reset proof path permits extraction. Unknown config
changes or NEEDS_RESET fail closed. Link-state reporting is not provided.

## Actual firmware prerequisite — no admission activation

The [retained pinned-firmware audit](../audits/2026-10-26-input-handoff-implementation.md)
identifies `VirtioNetDxe` in the actual OVMF CODE FFS inventory. Input's absence of
a consumer does **not** establish that network queues were never initialized.
Initial status zero, clearing BME, or resetting in this driver after allocator
startup cannot prove safety of historical DMA targets. Do not reuse
VerifiedInputHandoff or broaden its device match to admit network.

For this HTTPS fixture, prefer a separately reviewed and pinned OVMF build that
excludes VirtioNetDxe binding. Guest HTTPS does not require firmware networking.
Review the complete source/build options and binary FFS inventory, all alternative
network consumers and option-ROM paths, bootloader and pristine VARS/boot config.
Only then may a distinct authenticated launch declaration establish the
never-initialized premise; transport binding can still enable BME and requires
its own bounded handoff before ordinary device admission.

Alternatively, add an early trusted firmware/loader handoff before firmware DMA
backing can become reusable: exclusively stop/disconnect the network consumer,
retain its queue and packet backing until verified whole-device reset completion,
then clear/verify BME and prohibit reconnect. Audit the consumer's Stop/reset and
reclamation order; merely calling DisconnectController is not proof. Carry an
authenticated requester-bound receipt across boot into Host admission and preserve
failure quarantine. This must happen before native allocator use; an ordinary
late kernel reset is insufficient. Both approaches are parent work, not enabled
by this core.

The parent owns workspace/lock integration, native adapter/device claim, DMA and
launch contracts, stack (ARP/IP/TCP/TLS), guest execution and actual HTTPS proof.
The generic source contains no board, architecture, emulator or boot policy.

## Verification

Isolated Spark2 tree: `/tmp/aluminos-net-core.ZMBFtm`; Rust nightly-2026-10-26,
maximum eight jobs. `red.log` records the new net test failing for absent net APIs
before implementation. `green.log` records 22 passing tests: 10 existing input,
6 shared queue, 6 network. Network models reject any U8 QueueMemory access and
exercise exact header/length, odd and maximum frames, bounded polling, TX Busy
and reuse, malformed RX/TX, config changes, missing required features, strict
profile/config bounds, reset retry and quarantine on initialization/notify failure.
`x86.log` records successful `cargo build -p aluminos-virtio -p aluminos-net
--target x86_64-unknown-none -j 8`. These are freestanding library builds, not a
kernel link or native-adapter test. No local tests/builds, ARM target, QEMU, agents
or commits were used. The isolated workspace contains only the three driver
crates and does not modify the parent's workspace or lockfile.
