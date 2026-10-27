# ADR0033 — Native modern virtio PCI input core

Status: implemented library core; native backend and guest execution owned by parent integration.
Date: 2026-10-26.

## Context

Both guests now have genuine, capability-discovered virtio input devices. PCI
inventory alone does not type text or move the cursor. ADR0030 supplies exclusive
native Device/Bar capabilities; ADR0031 supplies authentic Domain, CpuBuffer and
DeviceBuffer ownership. The driver must consume these through a small adapter,
without coupling reusable device protocol logic to a kernel or architecture.

## Decision

Add `drivers/virtio` and `drivers/input` only. The native input crate defines
InputSource, InputSink, semantic keys and buttons, repeat/release states, absolute
axis updates and reset/loss notification. Virtio Linux-event numeric codes remain
private to the translator. This does not provide an evdev, POSIX or text ABI.
Composition and focus continue to belong to system interaction services.

The unsafe implementation boundaries are Transport and QueueMemory. Transport
retains the exclusive actual device, bounded BARs and admitted immutable domain.
QueueMemory retains actual published DeviceBuffer/page ownership. No raw CPU
reference into device-mutated memory is exported. Queue address values come only
from the owner after publication; physical integers, pointer casts and fake DMA
addresses are prohibited in the native adapter. Host tests use an explicitly
scripted simulated address space, never a production DMA constructor.

The adapter signatures are frozen in `drivers/virtio/src/lib.rs`; native event
signatures are in `drivers/input/src/lib.rs`. Integration details and inspected
native API methods are recorded in `drivers/virtio/README.md`. In particular,
Device::enable_memory does not confer bus-master authority; enable_dma requires a
real admitted backend operation. Borrowed domain/device backing must remain
permanently retained or safely owned; forgetting a borrowed wrapper cannot make
its referents live longer.

Modern PCI initialization walks the bounded conventional capability chain and
validates common/notify/ISR/device regions against actual BAR lengths. It rejects
cycles, invalid extents, overlapping selected regions and notification overflows.
It performs finite reset/status polling, ACKNOWLEDGE/DRIVER, VERSION_1-only feature
negotiation, FEATURES_OK readback, both queue setups and DRIVER_OK readback. No
packed rings, indirect descriptors, event index, ACCESS_PLATFORM or notification
data features are accepted. The native admitted coherent DMA domain must work
with the selected feature set; a platform requiring ACCESS_PLATFORM is unsupported.

SplitQueue is reusable and has no input protocol knowledge. Each descriptor owns
one fixed-stride buffer. The owner supplies LE scalar reads/writes and publication,
acquisition and doorbell barriers. The queue validates used-index distance,
outstanding ownership, descriptor ID and returned length; indices wrap at 16 bits.
A partial submission error poisons the queue. Device-readable status completions
must report zero device-written bytes. Ring storage and buffers share one retained
allocation per queue. Larger network/block chains are future extensions; there
are no network or block device drivers in this change.

The input driver discovers supported key/LED/absolute-axis bitmaps and signed
absolute limits with generation consistency checks. It fills eventq with writable
8-byte buffers, initializes statusq, decodes LE events, refills consumed buffers
and rings the typed transport doorbell. Statusq carries supported LED updates.
Pointer coordinates clamp and normalize to 0..65535; screen geometry is outside
the driver. Repeat events remain Repeat, release events remain Released, and
unrecognized events are ignored. Events are delivered only in SYN_REPORT batches.
The fixed 64-native-event batch capacity and SYN_DROPPED trigger explicit state
resynchronization at the next report. Fatal errors invalidate consumer state;
a configuration change requires reset/reinitialization instead of stale bounds.

Polling is the implemented delivery mechanism. NO_INTERRUPT is set in available
rings, MSI/MSI-X must remain disabled, and ISR reads only acknowledge status. No
interrupt registration or successful interrupt delivery is claimed.

## Reset completion and reclamation proof

Every driver, transport or queue drop, and every initialization error, retains
published hardware-visible allocations. ManuallyDrop begins before fallible
validation. Backend allocation failures must also retain any already published
storage. FAILED is diagnostic; it is not quiescence and never permits reclamation.

Runtime shutdown writes whole-device status zero and reads it back within a
caller-supplied finite attempt bound. Failure returns the complete driver for
retry. Success produces an opaque Quiesced object, bound to that driver and with
no restart method. Dropping it still retains owners.

The narrowly unsafe Quiesced::into_parts handoff requires platform evidence that
this exact requester's completed reset stops all DMA, exclusive ownership prevents
concurrent reactivation, and no copied addresses will be resubmitted. Reclaim each
DeviceBuffer through its native reclaim_quiesced API while Domain/Device backing
is still valid. Only then may pages be reused. A used index, completed payload,
FAILED status, timeout, or disabled interrupt is insufficient proof for queue-ring
storage. This intentionally favors quarantine over a partial-init use-after-free.

## Evidence and remaining integration

Focused host red/green tests use a scripted PCI device and real split-ring byte
layouts, including keyboard press/repeat/release, tablet reports, LED status,
capability bounds, reset timeout, feature rejection, partial allocation failure,
config mutation, queue corruption, publication order, batching/loss and index wrap.
Both crates build for x86_64-unknown-none and aarch64-unknown-none on isolated
Spark3 with CARGO_BUILD_JOBS=8. Logs and exact source hashes live in
`drivers/virtio/evidence`. No local build/test, QEMU, Spark1, agent or commit is
part of this work. Parent workspace, kernel, arch, firmware and policy are untouched.

Parent integration owns the Rust native adapter, workspace wiring, and real QMP
input execution. Model success is not evidence of genuine DMA or guest input
success. The native backend must meet the contracts before the core is installed.

## Primary reference

[OASIS Virtual I/O Device (VIRTIO) Version 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html):
§§2.1/2.4 status/reset, §2.7 split queues, §3.1 initialization, §4.1 modern PCI,
and §5.8 input configuration, queues and operation.
