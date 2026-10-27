# QEMU modern RX count: parent source review

Scoped source approval; no blocking defect found. The reviewer did not write
the emulator patch or its qtest. Parent-owned binary selection is described
separately below. No tests were rerun for this review; no guest acceptance is
claimed here.

## Correction and evidence

`toolchains/qemu/net-header/0004-modern-rx-num-buffers.patch:20` extends the
existing receive-count scatter/gather capture to VERSION_1. This is the
12-byte modern header even when MRG_RXBUF is absent. Virtio 1.2
[§5.1.6.4.1](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html)
requires count one for that configuration. The retained guest diagnostic
`run.wCw0oR8W` observed header stage 5, zero flags/gso and zero count, then
rejected it without relaxing the driver check.

Read directly from the frozen Spark2 candidate `hw/net/virtio-net.c`:
lines 1967–1972 capture only the existing count field; lines 1996–2005
ensure a successful non-mergeable receive consumes one buffer; lines
2008–2012 encode and scatter the count before used-ring publication at
2015–2022. Existing merged receive behavior is unchanged. Legacy non-mergeable
ten-byte headers do not enter the new condition. No device feature negotiation,
DMA address, queue ownership, CPU timer, memory model or guest policy is changed.

The retained actual-qtest code at `rx-header-qtest.py:130` poisons backing bytes;
lines 134–163 exercise a header split across descriptor elements, merged
buffers, payload integrity and descriptor guards. Its old-binary log records
0xa5a5 surviving in both modern non-mergeable cases; the candidate writes one.
Merged-count-two and legacy-ten-byte controls pass on both. This tests the
actual emulator, not a guest-driver mock. It does not replace an actual
AluminOS network/TLS guest run.

The artifact manifest reports only `hw/net/virtio-net.c` as the source delta,
unchanged configuration/static libslirp and unchanged ROM manifest. A separate
read-only SHA-256 of the frozen executable matched
`6ad09891e964cef55a10db8b86f238d6f3162bb84010bcf9f752b75d20985147`.
The prior source/runtime trust bounds in the slirp audit remain applicable.

## Parent integration

`xtask/src/main.rs:336` selects the new installation and network binary pin
only for Network. It still copies and verifies the binary and complete ROM
manifest before launch; old cases retain the old deadline installation.
The network launch contract and dependency pin match the candidate. The launch
test now verifies v2/v3 against their respective pins instead of requiring
the binaries to be identical. The original aggregate failures remain retained.
Clock qualification is unaffected by the sole network-device source change.

The subsequent guest snapshot is intentionally based on the stable integration
tree plus the recorded parent pin/test/contract changes and new emulator
evidence. Unfinished personality-runtime/TLS-owner work is not included or
approved by this review.
