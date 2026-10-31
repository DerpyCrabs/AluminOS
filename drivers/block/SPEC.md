# Native block contract

`BlockDevice` is a direct, single-owner Rust interface, independent of PCI or a
filesystem. Geometry counts 512-byte sectors with a read-only flag. One request
may be outstanding. Submission copies write bytes; completion returns an owned
read sector or the completed write identity. Busy, bounds and read-only rejection
preserve pending work. Completion does not promise power-loss durability.

The current hardware implementation is modern virtio-block; its
[specification mapping](../virtio/SPEC.md#block-io) identifies the implemented
protocol subset. [ADR0131](../../adr/0131-native-block-io.md) records ownership,
fault quarantine and the firmware handoff. [Verification](VERIFICATION.md)
distinguishes model checks, real disk I/O and injected-observation diagnostics.
There is no filesystem or native descriptor API in this contract.
