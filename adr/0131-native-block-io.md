# ADR0131 · Bounded native block I/O

Status: bounded design authorized; core independently reviewed. Actual read/write
and read-only diagnostics pass; injected guest-fault qualification is pending.

Use a direct Rust `aluminos-block` trait for one512-byte sector at a time. The
caller gets geometry, submits a read or a copied write, then polls for an owned
read sector or write completion. Busy/bounds/read-only rejection does not mutate
pending DMA. No fd, filesystem, process, address-space boundary or protocol
between native components is introduced. Completion is not a general power-loss
persistence guarantee.

## Ownership and wire scope

The modern1042 driver reuses the existing exclusive PCI transport, coherent DMA
adapter and quarantined split queue. It negotiates VERSION_1 and offered RO only.
Capacity is read as64 bits under a stable configuration generation. A readable
header/data buffer and writable data/status buffer use the existing two-descriptor
queue; only modern framing is supported. Read completion must report513 writable
bytes and write completion1, with success status acquired before exposing data.
Malformed length/id/status, transport failure and bounded timeout permanently
fail the driver; all published allocations and their owners remain retained.

The native trait/driver add zero unsafe sites. The model-only Transport wrapper
has one reviewed test boundary and delegates retained in-memory owners. Aligned
U32 accesses read the status byte plus driver-owned padding; no new byte/raw DMA
capability is added. The legacy boot1001 device is never claimed by this path.

Wire source: [VIRTIO1.2 §§2.7,4.1,5.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html).
Model regression rejects short/oversized used length, tail completion, missing or
error status, zero/unstable capacity, changed generation, out-of-range requests,
RO writes and pending reuse. A deferred write checks caller-copy ownership and
used acquisition before reuse. These are ARM host/model results, not guest I/O.

## Exact firmware handoff

A new disk file does not imply fresh DMA history. The pinned ARM firmware can
probe modern block devices. Its retained VirtioBlkExitBoot source resets device
status to0 before boot-services ring memory may be reused. The pinned QEMU block
reset drains its BlockBackend, then detaches queued requests. A distinct private
VerifiedBlockHandoff token must authenticate the exact closed block profile;
PCICFG status must already read0, and reset/readback must finish before bus
master clear, BAR sizing/mapping and native DMA admission. Wrong premise/profile,
nonzero initial status or missing readback must fail closed. The real diagnostic
will report actual initial/readback status; numeric metadata confers no authority.

Retained exact sources:

- `toolchains/firmware/arm/evidence/source-excerpts/OvmfPkg/VirtioBlkDxe/VirtioBlk.c`
  SHA25608502d1e84b1d786a9e38e231c3dfd1044e48eb6c548a63eff2d7ad4cc904b06.
- `toolchains/firmware/arm/qemu-evidence/source/hw/block/virtio-blk.c`
  SHA2569a772b903cca961b780ca1da49a990dc6b55651900606b5a7abf7fb6ba1ecc9a.

Firmware CODE/VARS/Limine and ordinary QEMU executable pins remain unchanged.
The new one-CPU512MiB ARM/KVM diagnostic admits exactly one modern test disk,
created afresh only under its ignored run directory. Firmware boot FAT remains
read-only and boot1001 unclaimed. Never accept a user-supplied existing disk.

## Required qualification

Missing API and weakened used-length controls must fail on ARM; retain failed
sources/logs. Actual guest must read known sectors, report capacity, reject bounds
and RO mutation, write only the designated test sector, acquire completion and
reread it. Independent host comparison must check the WHOLE raw image after quit,
including unchanged surrounding and boot sectors. Guest negative controls must
retain DMA on short/malformed completion and timeout, with their injection scope
explicit. No storage/filesystem acceptance follows from firmware boot or models.

Video, frozen browser archives and normal UI/app source are outside this change.
The parent owns any new remote-wrapper/default/demo admission after review.

## Parent core review

Source review checks modern framing, read-only negotiation,64-bit capacity,
copied write ownership, acquired owned reads, strict completion/status checks
and retained owners on failure/drop. Independent ARM verification passes eight
block controls and the affected virtio/audio/display/network/input package
suites (87 tests total). Removing the driver's exact used-length check fails;
restoration passes. The source-policy check also passes. Review output stays
under ignored target/parallel-arm-integration/block-core-review/.
This accepts the bounded core only. Actual firmware handoff, native guest disk
I/O and independent whole-image verification remain required qualification.
