# NVMe development

Status: complete for QEMU NVMe; both architectures qualified. This goal uses QEMU PCIe NVMe with disposable image files.
Physical SSDs and NVMe VFIO passthrough belong to a later goal. Intermediate execution was Spark-only. Final qualification also used Mind
with its pinned NVIDIA configuration, host validation and normal shutdown.

## Implementation

- Checked NVMe capabilities/wire formats, Identify/controller/namespace parsing,
  admin queues, one I/O queue pair, four independent DMA payload owners and
  asynchronous read/write/flush. Direct PRPs currently bound transfers to 8 KiB.
- Unknown/stale completions, transport failures and missing-completion timeouts
  stop reuse. Explicit cancellation proves accepted CC.EN=0 and CSTS.RDY=0 before
  retiring requests. Failed reset retains DMA, BAR and IRQ ownership. Restart
  never replays uncertain writes and revalidates namespace geometry.
- Native PCI discovery and protocol reset before BAR sizing, shared DMA domain,
  volatile phase observation and MSI-X routing. Interrupt mode is installed with
  the controller stopped, before rebuilding queues. The service snapshots event
  epochs before rechecking queues and waits with a request deadline.
- Common `BlockDevice` adapter for native 512-byte and 4-KiB formats. Partial 4-KiB
  writes serialize read/modify/write and preserve neighbors. It accepts owned or
  exclusively borrowed controllers; dropping unfinished borrowed work fences DMA.
- Bounded namespace channels transfer CPU-owned bytes only, with four admission
  slots, nonoverlapping ranges, flush barriers and channel/generation-bound
  receipt tickets. Notifications run outside locks. Channel failure closes
  admission; dropped clients cannot receive late completions.
- A native registry provides exclusive namespace clients to other services.
  Idle clients can be released/reclaimed. A local scheduler task retains PCI/DMA
  and executes channel requests through the common adapter. Channel admission
  can queue four requests; this service currently executes them serially.
  Native driver concurrency is separately qualified with four hardware requests.
- Browser and native C++ application paths start and join these device services.
  Normal shutdown disables the controller before retiring service ownership.
  Native DMA pages now use `reclaim_quiesced` after the core's accepted disable
  and RDY=0 proof; failed reset still forgets the whole bus. Host validation
  requires the 53,248-byte release after shutdown and before the service join.

MSI-X ordering matters: QEMU registers a CQ vector when creating the queue under
MSI-X ([upstream implementation](https://github.com/qemu/qemu/blob/v8.2.2/hw/nvme/ctrl.c)).
Creating queues first produced successful timer-polled I/O but no IRQ delivery;
that defect and its evidence are retained below.

## Reproduction

Use the existing system image and ordinary runner:

```sh
scripts/remote.sh host-test --machine spark-3 --case block
scripts/remote.sh build --machine spark-3
ALUMINOS_NVME=1 scripts/remote.sh run --machine spark-3 --timeout 30
ALUMINOS_NVME=write scripts/remote.sh run --machine spark-3 --timeout 30
ALUMINOS_NVME=fault scripts/remote.sh run --machine spark-3 --timeout 30
ALUMINOS_NVME=write-fault scripts/remote.sh run --machine spark-3 --timeout 30
ALUMINOS_NVME=flush-fault scripts/remote.sh run --machine spark-3 --timeout 30
ALUMINOS_NVME=cancel scripts/remote.sh run --machine spark-3 --timeout 30
ALUMINOS_NVME=timeout scripts/remote.sh run --machine spark-3 --timeout 30
```

The fixture creates fresh 8-MiB files for namespace 1 (512-byte blocks) and 9
(4-KiB blocks). `1` selects read-only edge probing. `write` additionally stages
an explicit trusted boot request; the guest requires the disposable controller
serial and exact namespace geometry. Discovery alone never enables writes.

The write workload covers 32 cycles of four simultaneous 8-KiB writes across
both namespaces, caller-buffer reuse, receipt acquisition, namespace flushes and
byte-for-byte read-back. The common adapter then tests all eight physical-block
starting offsets and lengths one through nine sectors. A separate scheduler task
uses only the registry/channel API, queues four reads, rejects duplicate claims,
checks data and reclaims each idle client, then performs an unaligned nine-sector
write, flush and read-back per namespace. Host verification independently
reconstructs the entire final images, including all untouched regions.

`fault` includes that workload and injects a one-shot EIO at sector 1024 of
namespace 1 using QEMU's [blkdebug](https://qemu.readthedocs.io/en/v11.0.0/devel/testing/blkdebug.html).
The independent consumer requires an actual device error, verifies that the
failed channel rejects later submissions, and then reads/flushes namespace 9
through the reset controller. A missing error, failed recovery, incorrect data
or repeated/missing recovery evidence fails qualification. `write-fault` instead
injects a one-shot write EIO at that sector; the submitted 0xa7 payload must not
appear in the final image. Because the injected error is one-shot, an automatic
retry would succeed and fail independent whole-image verification. Separate
request payloads and operation markers prevent confusing these scenarios.
`flush-fault` first completes a one-sector write through the common adapter,
then requires a device error from the first flush. It resets/reidentifies the
controller, reads and flushes the other namespace with IRQ evidence, and runs
the complete ordinary workload afterwards. The prior write remains in the
expected final image: failure of flush is not rollback. This verifies observed
image contents and error propagation, not persistence across host power loss.
`cancel` uses the ordinary QEMU file backend. A runtime test barrier signals the
independent consumer only after SQ publication, leaving the request unacquired.
The consumer drops its client; service cancellation fences the controller before
retiring request ownership, then restores queues. Namespace 9 must complete a
read/flush with IRQ evidence. The test does not require the backend still to be
processing the request: a CQ entry may already exist, but is never acquired by
the abandoned client. Both sides of the barrier have bounded waits.

Service partial-start failure now stops/joins already started owners. Service
loop exits close all published channels and join the diagnostic consumer even
when recovery fails; shutdown attempts every service join instead of stopping at
the first error. A native retirement probe publishes namespaces, starts a
consumer with an admitted pending request, withdraws the publisher and joins the
consumer with its expected failure exit. It then rejects stale claims and checks
that the registry is empty before publishing the normal service.

## Current evidence

Final host block suites: Spark `target/remote-evidence/spark-3/run.F6hxisI5/`
and Mind `target/remote-evidence/mind/run.ty28Wtvu/`.
All 60 NVMe tests and affected PCI/DMA/ACPI/block/virtio/fixture tests passed.
Coverage includes queue/CID wrap, out-of-order/stale receipts, malformed Identify,
PRPs, copied writes, bounds, timeout, retained DMA after failed reset, cancellation,
restart, IRQ ordering, RMW, borrowed-client retirement, cross-thread channels,
wrong/stale tickets, close races and reentrant notifications.

All seven Spark modes passed on kernel
`2cf14e19480e112d30104637357c9bfb2d2148cdc7ebdd3a3e0418e1f78b08d2`.
The raw authoritative outcomes and remote locations are archived in
`target/nvme-development/spark-matrix-v4.json`. Each outcome confirms full media
verification, browser interaction, persistent-root validation and normal shutdown.
Write modes also require pending-consumer retirement and native DMA release.

Mind passed all seven modes (ten complete cycles) on kernel
`782c16d1ec4b8b8eadbb1b39d74839f89efb8cb0a3e4f0deaab67eb5aefe3784`.
Every cycle passed media, ext4, GPU presentation and orderly shutdown validators;
the successful runner result also confirms persistent-root publication.

| Mind mode | Report under `target/remote-evidence/mind/` | Cycles |
| --- | --- | --- |
| Read | `run.UOEVgev8` | 2 |
| Write | `run.Hrlz8i7s` | 2 |
| Read EIO | `run.wQ4FTE2z` | 1 |
| Write EIO | `run.vGrtIpVF` | 1 |
| Flush EIO | `run.6ZzYHjKg` | 1 |
| Cancel | `run.ioAeY13S` | 1 |
| Timeout | `run.d0q5EPno` | 2 |

Full outcomes and kernel identities are archived in
`target/nvme-development/mind-matrix-v6.json`. The final Spark workflow is
`target/remote-evidence/spark-3/run.NjIfqcRn/`; its authoritative outcome is
archived in `target/nvme-development/spark-final-v6.json`.
The same 47 changed executable source files were compared by SHA256 on both
runners and the desktop. The manifest is
`target/nvme-development/final6-source.json`, aggregate SHA256
`37379d129a840cef91df8b4f08b177a835b28b49775bd4fd7d004bfeda399646`.
No source changes occurred during this final Mind matrix. Final fault/cancel
runs use five seconds of ordinary window dragging and a 30-second maximum;
other Mind modes used the standard drag and a 60-second maximum.


Final Mind qualification uncovered and corrected four integration defects:

- Runtime NVMe request modules must be admitted by strict ESP validation.
- Q35 must admit the exact QEMU `1b36:0010` endpoint to its DMA domain. The fixture
  explicitly disables QEMU's legacy Intel ID; A2000 pins are unchanged.
- Adding NVMe exhausted the fixed 128-entry retained MMIO cache during NVIDIA
  startup. Metadata now grows fallibly within the authorized VA aperture; the
  regression covers 512 mappings, exhaustion and uncommitted-slot reuse.
- NVMe browser qualification must invoke ordinary Ctrl+Alt+Delete shutdown before
  QEMU exit. It now shares the existing device-diagnostic shutdown path.

Failed Mind reports are retained: `run.03LjYLLW`, `run.jsRWaoyN`, `run.wVTiYHGD`,
`run.r3UHf82w` `run.vRNTIuUg` and `run.Ia6utUUn`. The diagnostic MMIO failure recorded 128 maps,
21 live leases and substantial free aperture, identifying metadata exhaustion.
Fast completions may deliver IRQs before a task sleeps: validators require actual
IRQ notifications and consistent counts, rather than requiring a sleep. Both
immediate completions and invalid/timer-only evidence have regression tests.

The painting analyzer also incorrectly required timestamps from independent SMP
producers to follow publication order. It now retains contiguous-sequence checks
and validates time within paint phases and task execution intervals. Regression
tests cover cross-producer publication and genuinely regressed phase/task times.
The failed `run.Ia6utUUn` trace also lost two observer events; it remains failed
and archived, not counted as a successful qualification.


Earlier reports remain under `target/remote-evidence/spark-3/`:

| Report | Evidence/limit |
| --- | --- |
| `run.ONOgXnZB` | Failed: runner shut down before initial probe completed; now waits for probe. |
| `run.FPO5EyhR` | Read-only media/lifecycle passed; IRQ delivery was not yet measured. |
| `run.7VW1Jh11` | Four timer wakeups, zero IRQs; retained unfavorable evidence. |
| `run.LAGO2ssY` | Corrected MSI-X order: four IRQ wakes, zero other wakes. |
| `run.2wcQVduz` | Native concurrent write/flush workload and whole-media verification. |
| `run.syfLs963` | Common adapter/RMW workload, IRQ wakes and whole-media verification. |
| `run.MyI7FNe6` | Client drop after SQ publication, before acquisition: fence/reset, independent IRQ I/O and full workflow passed. |
| `run.ozKAlb17` | Flush EIO: prior write retained, reset, IRQ and full subsequent workload passed. |
| `run.OZ5sIXri` | Write EIO: unchanged target sector proves no automatic replay; reset, IRQ and full workflow passed. |
| `run.0hFtFcMF` | Read-EIO regression on the same kernel as the write-EIO run: recovery, IRQ, full media/root/shutdown passed. |

Generated logs remain ignored under `target/nvme-development/` and runner report
paths. Failed runs are retained. No physical SSD has been accessed.

## Delayed backend

`scripts/nvme_delay.py` implements a local Unix-socket, fixed-newstyle NBD fixture
for regular disposable image files, following the
[NBD protocol](https://github.com/NetworkBlockDevice/nbd/blob/master/doc/proto.md).
It persists one target write before delaying its reply; later target writes are
logged but not delayed, so command replay can be counted independently. It owns
and joins its worker, interrupts waits during cleanup and records raw events in
the invocation archive. No host block device or kernel NBD mapping is involved.

Three tests in the ordinary Spark block suite passed, including real `qemu-io`
write/flush/read-back, one-shot delay, bounds, malformed negotiation and cleanup
before connection or during a held reply. `ALUMINOS_NVME=timeout` connects this
backend to namespace 1 in the ordinary VM; namespace 9 retains its regular file
backend. Both runners close the backend after QEMU, including failure cleanup.
Host verification requires the complete ordered delay log, the exact write
identity, a delay beyond the driver deadline and no repeated target submission.
The guest timeout/recovery evidence is the full Spark run cited above.

## Scope of completion

The common block API and native namespace clients are qualified on QEMU, including
512-byte and 4-KiB namespaces, four hardware requests, bounded 8-KiB direct-PRP
transfers, cancellation and recovery. This does not establish qualification for
physical controllers, additional NVMe command sets or power-loss durability.
Physical NVMe passthrough and hardware qualification remain a separate next goal.
