# ADR-0057: Modern virtio-net receive buffer count

Status: **Spark2 derivative frozen; focused real qtest red/green proof complete**.
Parent owns network-only pin/contract selection and actual AluminOS acceptance.

The retained Spark2 QEMU 8.2.2 network derivative has executable SHA-256
`a958341cffa899c9303db4891598f8e84c823544e6131e2a4cb46a8178517072`.
Its `hw/net/virtio-net.c` SHA-256 is
`b2ed7a397329035c25ec1dcba70ea0ac87fc5e096d514210de31471a5084723a`.
Read-only source inspection confirms VERSION_1 selects a twelve-byte header,
but `receive_header` copies ten bytes and `virtio_net_receive_rcu` writes the
buffer count only with MRG_RXBUF. Thus bytes 10–11 are left as supplied by the
guest for modern non-mergeable reception. The parent then confirmed the actual
guest observation in `run.wCw0oR8W`, log
`run-1793046766250682947-2989410/x86_64-network-1793046783552387724-2989410`:
`NET driver diagnostic=[5, 0, 0]` (stage 5, flags/gso zero, num_buffers zero),
followed by poll `Device(Protocol)` and TESTFAIL35. The normative driver check
was unchanged. This confirmation authorized the separate derivative.

[Virtio 1.2 §5.1.6.4.1](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html)
requires the device to set num_buffers to one without MRG_RXBUF. Preserve the
guest's twelve-byte header and count validation; the defect belongs in the
board's emulator dependency, not shared guest code.

Upstream [c17ad4b11bd268a35506cd976884562df6ca69d7](https://github.com/qemu/qemu/commit/c17ad4b11bd268a35506cd976884562df6ca69d7)
(“virtio-net: Fix num_buffers for version 1”) establishes the same correction.
It assigns one to a local header in a later receive implementation. Current
master was inspected at `d73149283205645625bfa9fe029cfb68e4c4a9ae`: that assignment
is present, but the visible receive path copies ten header bytes, and its
num_buffers writeback is still conditional on mergeability. Merely assigning
the local field is therefore not a sufficient 8.2.2 backport. The current-master
observation is source-only; no current-upstream executable was tested.

The [applied patch](../toolchains/qemu/net-header/0004-modern-rx-num-buffers.patch)
extends the existing num_buffers scatter/gather destination capture to
VERSION_1. Existing endian-aware count writeback then stores one on successful
non-mergeable reception before returning descriptors. Legacy non-mergeable
ten-byte headers and mergeable packet counting keep their existing behavior.

The focused [real QEMU qtest](../toolchains/qemu/net-header/rx-header-qtest.py)
follows retained `tests/qtest/virtio-net-test.c` socket-backed RX and libqos's
modern PCI common configuration layout. It poisons receive memory, injects an
Ethernet packet through a socket backend and inspects guest memory and used
rings. The old frozen executable exits 1 with both modern non-mergeable cases
retaining `0xa5a5` in num_buffers (contiguous header and descriptor boundary
between count bytes). The mergeable two-buffer case and legacy ten-byte case
pass. The candidate exits 0 with all four cases passing: modern count one,
mergeable count two, legacy payload starting at byte ten. Every case checks
the offload-free header, payload bytes, used lengths, IDs and descriptor-end
guards. These are real emulated device interactions, not a mocked header
writer. Logs: [red](../toolchains/qemu/net-header/evidence/qtest-red.log) and
[green](../toolchains/qemu/net-header/evidence/qtest-green.log).

## Frozen artifact and provenance

Root: `/home/crab/qemu-tsc-deadline-net-header` on Spark2 (`spark-a862`).
Executable: `build/qemu-system-x86_64`, with identical read-only retained copy
at `output/qemu-system-x86_64`.
SHA-256: `6ad09891e964cef55a10db8b86f238d6f3162bb84010bcf9f752b75d20985147`.

ROM path: `/home/crab/qemu-tsc-deadline-net-header/src/qemu-8.2.2/pc-bios`.
Complete parent-format ROM manifest SHA-256, unchanged:
`ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4`.
Read-only ROM snapshot is additionally retained at `output/pc-bios`.

The build copied the accepted ADR0056 source and dependencies, retaining all
three deadline/invariant-TSC patches. Only `hw/net/virtio-net.c` differs in
non-bytecode source inventories, before and after building. Its new SHA-256 is
`2dbb727ddf940dabf7e6dc7edf0125fbb88888c354c993090392ac002012fd41`;
patch SHA-256 is
`a23732d1f8c8826590a05615324d5ffc00c50547ba13f4fe4b89cbe505d6735e`.
All old source files, including ROMs and bytecode, remain inventory-identical.
The old executable still has its original `a958341c…` hash. Full inventories
also confirm both `run.Vw2FOBzI` and `run.wCw0oR8W` remain unchanged.

The identical configure options and config-host.h were verified. Only the
x86_64-softmmu executable was built, using `ninja -j8 qemu-system-x86_64`.
Private Meson 1.2.3 and Ninja 1.13.2, the retained resolved dtc source, and
Ubuntu libslirp 4.7.0-1ubuntu3.1 were preserved. Static libslirp archive SHA-256:
`7e0af01f606c4aa66a0cd13ae1c8dc44cab69c502ba27553bd714140ea2fa1c8`.
ELF dependency and symbol evidence confirms static libslirp; other libraries
remain dynamic. The private RUNPATH relocates to the new root's sysroot.
The same trusted Spark2 host-library assumption as ADR0056 applies.

See [artifact identity](../toolchains/qemu/net-header/evidence/artifact.json),
[provenance](../toolchains/qemu/net-header/evidence/provenance.txt), and
[verification](../toolchains/qemu/net-header/evidence/artifact-verification.txt).
No local builds/tests/VMs, other hosts, broad unrelated tests or guest-driver
changes were used. Parent pins and contracts were untouched. The qtest uses
the real socket backend to isolate device-header behavior; actual libslirp
network traffic and AluminOS acceptance remain the parent's integration work.

Evidence is retained under [net-header/evidence](../toolchains/qemu/net-header/evidence/).
