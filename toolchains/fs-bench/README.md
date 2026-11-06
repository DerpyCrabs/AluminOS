# Linux filesystem workload comparison

Run from the desktop through the normal remote runner:

```sh
scripts/remote.sh fs-bench --target aarch64 --timeout 1800
```

Requires Spark3's prepared `AluminOS-linux-comparison` Ubuntu guest and pinned
QEMU/libslirp/firmware. Creates a new writable root overlay; the existing root
is only a backing file. All execution is remote. The VM is shut down on exit.
The timeout bounds guest setup and measurements; it is not a mandatory delay.

The benchmark uses 4 KVM vCPUs on Spark cores 5–8, emulator/I/O on core 9,
8 GiB RAM, and one preallocated 64 GiB raw virtio-blk disk. Host I/O uses
`cache=none,aio=threads`, with discard disabled. It is an ARM Linux guest over
the host ext4 filesystem, not bare-metal storage or AluminOS performance.
The inherited virtio device reports rotational storage; Btrfs therefore uses
its default non-SSD policy. This comparison does not establish the best tuned
NVMe configuration. Guest kernel/tool versions are recorded, not inferred from
the host's version.

The dedicated disk is identified by its exact virtio serial and size; the
guest refuses a mounted or partitioned device. Only this scratch disk is
formatted. ext4 lazy initialization is disabled to avoid background inode
initialization during measurement. Other format defaults are retained;
mounts disable discard. XFS reflink and Btrfs CoW remain enabled.

Workload: upstream `NullVoxPopuli/disk-perf-git-and-pnpm` commit
`535aef76843fe52d6336604111708d884110a0e5`, Node 22.11.0, pnpm 10.2.1.
Packages are fetched before timing. Each tested filesystem contains both the
pnpm store and four independent project copies. Installs use `--offline` and
`--frozen-lockfile`. pnpm's default import strategy is retained: filesystem
features may affect its choice of reflinks/hardlinks/copies. This measures the
whole development workload, not isolated disk bandwidth.
Upstream lifecycle scripts run unchanged. `--offline` prevents package fetching,
but does not sandbox scripts' networking: Prisma starts an asynchronous
checkpoint helper. Its remaining process caused the pilot's busy unmount;
bounded quiescence handles this outside the timed command interval.

Measure `git clean -Xfd && git clean -fd` and cached `pnpm install`, with one
worker and four concurrent workers. Batch wall time is time until all workers
finish, not per-worker time. Three fresh-format rounds rotate filesystem
order; round zero is retained as a pilot and excluded from aggregates. The
reported ranges and medians use two complete subsequent rounds. Setup installs
warm the package store; no cold-cache claim is made.
Every batch starts after `sync`; post-command drain time is recorded separately.

`target/remote-evidence/spark-3/<run>/` contains the runner report and fetched
logs. Invocation artifacts contain `results.tar`: every worker log, all 36 raw
measurements, environment/revision metadata, mount options, space use and a
completion marker. VM disks stay in the remote invocation's excluded `build/`.
If setup or unmount fails after a complete filesystem batch, the preserved
guest can be resumed with `ALUMINOS_FS_BENCH_RESUME` set to its absolute remote
invocation path. The runner requires its VM to be stopped, creates another
root overlay, reuses the scratch disk, and skips only complete batches. It
does not silently discard partial measurements. Failed invocation logs remain.
`results.py` rejects partial, duplicate, missing-worker and invalid-duration
results before computing medians and ranges. Its unit tests run on Spark:

```sh
ssh spark-3 'cd /home/crab/Projects/AluminOS-build/toolchains/fs-bench && python3 -m unittest test_results -v'
```

This benchmark does not measure Git worktree creation itself, cold clone,
compilation, crash recovery or prolonged nearly-full filesystem behavior.

## Measured result (2026-11-06)

Spark3, Linux 6.8.0-147-generic, e2fsprogs 1.47.0, xfsprogs 6.6.0,
btrfs-progs 6.6.3. Median batch seconds from rounds 1 and 2:

| Operation | ext4 | XFS | Btrfs |
|---|---:|---:|---:|
| Clean, one project | 5.14 | 9.55 | 9.93 |
| Offline install, one project | 11.76 | 14.62 | 14.96 |
| Clean, four concurrent projects | 7.96 | 36.12 | 21.02 |
| Offline install, four concurrent projects | 32.16 | 53.96 | 82.58 |

ext4 led these workloads in this VM. This is not evidence of a universal
filesystem ranking, current-mainline-kernel performance, or equivalent speed
after porting to AluminOS. Median post-command sync drains were 0.01–0.52 s.

Final report: `target/remote-evidence/spark-3/run.uRequj4q/summary.md`.
Raw archive and final two-round aggregates are under its
`logs/run-1793972658309618441-985710/` directory. The initial attempt
`run.T8A0QrGt` stopped on a busy unmount after XFS; completed pilot measurements
were retained and resumed. CPU affinity was first applied after boot in that
pilot and before boot in the resumed VM. All pilot rows are excluded from
aggregates, independent of their measured performance. Final guest was shut
down; no QEMU process remained on Spark3.
