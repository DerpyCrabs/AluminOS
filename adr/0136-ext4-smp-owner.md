# ext4 owner and cross-CPU clients

The volume, cache and device remain exclusively owned by one scheduler home.
Clients on other CPUs submit bounded requests through the same channel used by
ordinary browser profile storage. No mailbox lock spans a context switch or
block-device polling. The shared channel stores `Homes`, not an access union
that can contain a non-Sync local scheduler; no unsafe Sync implementation is
introduced.

The namespace qualification starts the ordinary SMP runtime and submits clients
to CPU1 and CPU2 while CPU0 advances the volume. Each client verifies writes,
sync and reads; an explicit conflict/handoff checks component-owned record locks.
Both clients restore fixture bytes and are joined before the local namespace,
libc/backend tests and clean volume retirement finish. Host e2fsck/content checks
remain mandatory. This tests correctness, not throughput or power-loss behavior.

`kernel/src/ext4_smp.rs` has one unsafe operation: transferring the boot-owned
MP/Host resources to `smp_runtime::start`, under its existing caller contract.
The former separately constructed primary scheduler is removed. The undispatched
foreign scheduler remains solely for negative owner-admission tests.

Verified reports under `target/remote-evidence/`: `spark-2/run.6mTD1TsC`
(x86 SMP), `spark-3/run.Gi7IJaYS` (ARM SMP), and `mind/run.nIv1Dq8G`
(ordinary A2000 browser write/shutdown/restart/read). Independent final audit confirmed these outcomes and found two retired-build
cleanup defects; the old bootstrap stages were removed and the dependency
include restored under its own name, with regression coverage in
`tests/browser-harness/test_contract.py` (`mind/run.yZpjKsc9`). These results do
not certify the unrelated outstanding repository-wide architecture-policy inventory.
