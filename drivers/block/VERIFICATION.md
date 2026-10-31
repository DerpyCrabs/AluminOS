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
Separate READ-only diagnostic cases now qualify rejection of injected observed
used-length/id/timeout and actual frame retention. These are not genuine QEMU
corrupt completions or a naturally hung backend.
Video/browser pins, UI/app sources, wrapper/default/demo are unchanged.


Final ordinary qualification after the shared DMA adapter refactor also passes:
RW `run-1793413156907562629-494729`, RO `run-1793413182179286686-496576`.
Both recheck the complete image and all four boot FAT hashes after clean quit;
RW changes sector17 only, RO changes zero bytes, with the same hashes above.

Diagnostic commands use the same ARM512MiB/one-CPU profile:

```
cargo +nightly-2026-10-26 xtask run --target aarch64 --case block-short-used --timeout 30
cargo +nightly-2026-10-26 xtask run --target aarch64 --case block-bad-used-id --timeout 30
cargo +nightly-2026-10-26 xtask run --target aarch64 --case block-timeout --timeout 30
```

Malformed-id run `run-1793413110078307674-491067` observes real0/injected1 once;
timeout run `run-1793413130264431916-492545` observes real1/injected0 98555 times
within100000 polls. Each rejects with Device/Timeout respectively, remains sticky
on resubmit/poll, and retains the same actual Frames tuple after driver drop
(free-pages115672 before/after). Each whole disk remains unchanged. Short-length
qualification and the exact-source provenance are recorded below.

The actual weakened-driver red is `run-1793413050314219277-486210`: only
`drivers/virtio/src/block.rs` differs from green
`run-1793413003274930089-482477`. Removing exact used length validation produces
BLOCK FAIL / TEST FAIL because the short observation was accepted. Restored
source rejects513->512, stays faulted and retains DMA. Original and failed runs
remain preserved. A second ARM mutation broadens timeout suppression from only
index1 to any nonzero index; the new production-observer control fails on index2.
Six host block controls and that observer control pass after restoration.

Final short-length run `run-1793413324792804719-507306` uses the guarded
known-scalar-only observer. It rejects513->512 once, remains sticky, retains
free-pages115672, and changes no test or boot image bytes. Across all five final
cases, the thirteen current native source files are hash-identical to their frozen
build manifests (including block driver, queue, native DMA adapter, guest and
handoff). The local replay summary is
artifacts/platform/block-final-evidence.json; original full evidence remains on
Spark1 under each target/xtask/logs/run-* directory.

Full ARM `cargo +nightly-2026-10-26 test --locked -p xtask` passes128 tests with
7 existing ignored; the selected new platform observer control passes separately.
`python3 scripts/arch-check.py` passes. An initial incorrect --bootstrap-only
invocation is retained at the end of block-final-host-tests.log; the successful
policy rerun is in block-short-used-final02.log. No passing suite was rerun for
that command-line correction. All new native and observer-test unsafe budgets0;
existing native DMA boundary remains5, with no new capability or raw access.
