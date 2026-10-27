# QEMU modern receive-header correction

This directory owns the board emulator dependency correction described in
[ADR0057](../../../adr/0057-virtio-net-receive-header.md). Guest code and launch
pins are deliberately owned by the parent integration task.

Frozen Spark2 executable:
`/home/crab/qemu-tsc-deadline-net-header/build/qemu-system-x86_64`.
SHA-256: `6ad09891e964cef55a10db8b86f238d6f3162bb84010bcf9f752b75d20985147`.
ROM path: `/home/crab/qemu-tsc-deadline-net-header/src/qemu-8.2.2/pc-bios`.
Complete ROM manifest SHA-256:
`ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4` (unchanged).
The focused red/green proof and artifact verification are complete.

The parent's actual Spark2 guest diagnosis was `[5, 0, 0]`: stage 5,
flags/gso zero, num_buffers zero, followed by `Device(Protocol)` and TESTFAIL35.
The old binary also fails the real socket-backed qtest with a poisoned count:
`0xa5a5` survives receive in both contiguous and split-descriptor headers.

## Recipe and qualification

Run only on Spark2 (`spark-a862`). Copy the files here to a separate script
directory. Retain the accepted `/home/crab/qemu-tsc-deadline-slirp` installation.
The test is a standalone Python client of QEMU's real qtest protocol. It follows
the retained QEMU socket RX test and modern PCI libqos register layout; it does
not replace device behavior with a mock or boot a guest OS.

1. Run `python3 rx-header-qtest.py /home/crab/qemu-tsc-deadline-slirp` and retain
   the expected exit 1 with exactly the two modern non-mergeable failures.
2. Run `bash build.sh`. It requires a new
   `/home/crab/qemu-tsc-deadline-net-header`, copies the retained source and
   private dependencies, applies only patch 0004, and builds only
   `qemu-system-x86_64` with eight jobs and identical configure options.
3. Run `python3 rx-header-qtest.py /home/crab/qemu-tsc-deadline-net-header`;
   require all four cases to pass and exit 0.
4. Run `python3 verify.py` once to verify the isolated source delta, unchanged
   old source inventory, executable copies, static libslirp archive, identical
   config-host.h and complete ROM manifest. It creates the ROM snapshot and
   artifact identity under the candidate's `output/` and `proof/` directories.

The qtest checks VERSION_1 without MRG_RXBUF with contiguous and split headers,
MRG_RXBUF across two receive buffers (count two), and a legacy ten-byte header.
Every case checks the used ring, full zero/offload-free header, exact payload
offset/content, used length and descriptor-end guards. Both modern
non-mergeable cases require one. QEMU/socket waits and process cleanup are
bounded. Host failures remain errors rather than expected red results.

The retained source already contains the three accepted deadline/invariant-TSC
patches. No release upgrade or unrelated upstream net refactor is imported.
Source inventories exclude only generated Python bytecode when comparing new
and old sources; old-source preservation uses the full inventory. The same
Ubuntu libslirp 4.7.0-1ubuntu3.1 static archive is used. Other libraries remain
dynamic; the private RUNPATH relocates to the new root. This is a recipe and
provenance record, not a claim of hermetic or path-independent output.

Evidence and exact artifact identity are in `evidence/`. AluminOS guest
acceptance, including the network-only pin/contract selection, belongs to the
parent and is not established by a qtest pass.
