# Native block contract

`BlockDevice` is a direct, single-owner Rust interface, independent of PCI or a
filesystem. Geometry counts 512-byte sectors with a read-only flag. The driver
reports its queue depth and maximum range. Nonempty, sector-aligned requests
must fit entirely within capacity. Submission copies write bytes; completion
returns owned read bytes or the completed write range. Independent ranges may
complete out of order. Overlap stays busy until the previous completion is
acquired, so its range identifies the pending request without exposing DMA.
Busy, bounds and read-only rejection preserve pending work.

Write completion alone does not promise power-loss durability. Explicit flush
requires all preceding completions to be acquired and excludes new submissions
until its completion is acquired. Unsupported flush is an error, never a no-op.
Faults poison the device and retain all potentially active DMA allocations.
The current implementation copies through fixed DMA buffers; zero-copy and
scheduler-integrated waiting are not yet implemented.

The current hardware implementation is modern virtio-block; its
[specification mapping](../virtio/SPEC.md#block-io) identifies the implemented
protocol subset. [ADR0131](../../adr/0131-native-block-io.md) records ownership,
fault quarantine and the firmware handoff. [Verification](VERIFICATION.md)
distinguishes model checks, real disk I/O and injected-observation diagnostics.
There is no filesystem or native descriptor API in this contract.
