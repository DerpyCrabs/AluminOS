# Bounded ARM native block diagnostics

This checkpoint covers a direct typed sector interface and one exclusive modern
virtio-blk test disk. It adds no filesystem, guest process, address-space layer
or general persistent-storage acceptance. [ADR0131](../../adr/0131-native-block-io.md)
records ownership, exact firmware/QEMU handoff source hashes and the test scope.

Runner: Spark1, nightly2026-10-26, at most two Cargo jobs. Actual KVM guests use
512MiB and one CPU. All output stays in the allocated tree
`/home/crab/Projects/AluminOS-platform-d72254c1` under ignored target/ or artifacts/.
No existing disk path can be supplied. Each run creates a NEW65536-byte raw file
with create_new; symlinks/existing files are rejected. Only this modern1042
function is claimed. The transitional boot1001/FAT stays read-only and unclaimed.

Commands, with the documented local Cargo cache/PATH environment on that runner:

```
cargo +nightly-2026-10-26 test --locked -p aluminos-virtio --test block
cargo +nightly-2026-10-26 test --locked -p xtask --test block
cargo +nightly-2026-10-26 test --locked -p aluminos-platform-tests modern_block_handoff
cargo +nightly-2026-10-26 xtask run --target aarch64 --case block --timeout 30
cargo +nightly-2026-10-26 xtask run --target aarch64 --case block-ro --timeout 30
```

The missing API fails first on ARM. Eight core tests pass, including copy/Busy
ownership, completion acquisition before reuse, full64-bit capacity/sector,
zero/unstable capacity, RO and bounds rejection, read/write short/oversized used
lengths, tail id, missing/error status, timeout and retained DMA after fault/drop.
A specific unchecked-used-length mutant accepts a short completion and fails;
the restored driver passes. Existing virtio GPU/network/sound/queue tests pass.
Five host controls verify complete disk images, neighbor corruption, symlink and
existing-disk refusal, closed ARM launch and exact firmware source hashes/order.
The platform handoff test rejects initial nonzero status and legacy boot1001
without command/BAR mutation. Source policy passes; native new unsafe budget0.

Actual read/write run: `target/xtask/logs/run-1793412059071997305-431798/`, child
`aarch64-block-1793412084314075596-431798`. Actual PCI inventory has three functions.
The PCICFG handoff observes initialstatus0/reset readback0 BEFORE BME/BAR sizing.
The typed driver reports128 sectors, reads/verifies LBA0 and127, rejects128/MAX,
then copies a write to17, rejects pending reuse, acquires512-byte completion and
rereads the exact original pattern despite caller-buffer mutation. Independent
host comparison checks ALL65536 bytes against the prelaunch image with only
sector17 permitted to change. Before SHA256:
`58e09ad19ebb42617231c2916c4e9c1827ce90c828e7fea3d7bd0dfcc044a4a7`;
after: `6d31236c795f560dee16fd97d3ac769cc45c38e73a95ae4f09b89ac7e4f64ad9`.
The preserved boot-image manifest independently verifies all four FAT entries
after quit. The first host-report boot label was subsequently backed by this
separate hash replay; current harness records the actual check output itself.

Actual read-only run: `target/xtask/logs/run-1793412179762963192-439550/`, child
`aarch64-block-ro-1793412199646002438-439550`. RO geometry is true, writes are
rejected before submission, and reread remains original. ALL image bytes and
the before/after SHA256 remain58e09ad1… . Both runs shut down through guest PSCI
with clean QMP guest-shutdown; neither is a compile-only or firmware-boot claim.

Raw commands, source manifests, serial, disk images, hashes and lifecycle logs
remain in those frozen runs. Local command logs are under ignored
artifacts/platform/block-*. No failed run or unfavorable data was deleted.
Guest handling of injected observed used-length/id/timeout and actual frame
retention is still pending and will be labeled separately from real QEMU faults.
Video/browser pins, UI/app sources, wrapper/default/demo are unchanged.
