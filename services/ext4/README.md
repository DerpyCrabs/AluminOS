# Native ext4 qualification

This is a constrained Linux-derived ext4/JBD2 port, not the complete Linux VFS,
page cache or filesystem feature set. `toolchains/ext4/prepare_*.py` extract
pinned donor routines and check their source context; the Rust owner supplies
bounded requests and native block I/O. Preserve donor notices. Combined-image
distribution is not cleared by this private-use qualification.

## Working boundary

- Journaled regular files and directories, sparse data, truncate, hardlinks,
  symlinks, rename, open-unlink, mode/ownership metadata and file/directory sync.
- Recovery and orphan reclamation, explicit device FLUSH, terminal failure on
  uncertain I/O, bounded native task channel and exclusive volume owner.
- Native libc descriptors, directory-relative operations, private eager-copy
  mmap, nonblocking POSIX record locks tied to inode/component identity.
- Real Git init/object/index/tree/checkout/status across seven fresh guests.
- Real SQLite Unix VFS in DELETE/EXTRA mode: committed rows persist, conflicting
  writers return BUSY, a spilled uncommitted transaction recovers in a fresh VM.
  Linux SQLite independently recovers a copy; e2fsck and content oracles check
  the disposable ext4 volume after every stage.
- Upstream Ladybird cookies/localStorage/HSTS persist across two fresh guests,
  using its real SQLite stores. Profile/origin isolation, private directories,
  independent database contents and final allocation reclamation are checked.

The supported image contract is enforced by mount/operation admission. The
qualified images use 4 KiB blocks, 256-byte inodes, extents, metadata checksums
and an internal journal. Unsupported features/layouts return errors; do not
interpret `mke2fs` defaults as this contract. Read-only admission never silently
replays a dirty journal.

## Important limits

- Ordinary A2000/SMP desktop uses ext4 for persistent profile state. On Mind,
  four CPUs run the actual browser through profile write, clean shutdown and a
  fresh read-only verification visit. Both cycles verify cookies/localStorage/HSTS,
  pixels, zero retained handles/requests/dirty state and Linux e2fsck.
  Evidence: `target/remote-evidence/mind/run.nIv1Dq8G/summary.md`.
- `ext4-namespace` runs the ordinary owner on CPU0 and clients on CPU1/CPU2,
  checking lock conflict/handoff and concurrent write/sync/read, followed by the
  native namespace/libc/backend suite. Both architectures require four delivered
  CPU timers/interrupts and joined clients, plus independent disk verification.
  Final reports: `spark-2/run.6mTD1TsC` and `spark-3/run.Gi7IJaYS`. Guest execution
  took about 20 s under cross-ISA x86 TCG and 9.5 s under ARM virtualization;
  the watchdog is a ceiling and does not delay successful completion.
- Native paths currently require UTF-8. Full Git workflows involving child
  processes are not qualified. Shared file mmap and blocking record locks are
  unsupported. Private mmap does not write changes back to disk.
- No ACLs, supplementary groups or superuser DAC bypass; no general cross-volume
  mount namespace. Replacing a distinct target directory during rename is not
  implemented. Directory traversal and transaction sizes are bounded.
- The owner admits 32 queued requests / 256 KiB of request payload. File I/O is
  split into bounded transfers; this is not Linux writeback or parallel inode
  mutation. Current writes synchronously journal and checkpoint.
- Native mount cache: 64 KiB clean + 64 KiB dirty payload, plus one active
  transfer and bounded slot overhead. Transport DMA is a separate bound.
- QEMU process exit is not evidence of power-loss safety. Recovery model tests
  separately lose volatile cache, interrupt commit/checkpoint, reorder/tear
  writes and inject I/O/FLUSH failures. The SQLite hot-journal test establishes
  application-interruption recovery, not the full power-loss matrix of SQLite.

## Reproduction and retained evidence

Run executable checks remotely; the desktop only edits, syncs and commits.

```sh
scripts/remote.sh engine-build --runner spark-2 --target x86_64 --case browser-ext4
# Use its printed manifest for two page-driven CPU browser boots:
ALUMINOS_CURRENT_ENGINE=/absolute/printed/manifest.json@sha256 scripts/remote.sh run --runner spark-2 --target x86_64 --case browser-ext4 --timeout 75
scripts/remote.sh engine-build --runner spark-2 --target x86_64 --case profile-ext4
ALUMINOS_CURRENT_ENGINE=/absolute/printed/manifest.json@sha256 scripts/remote.sh run --runner spark-2 --target x86_64 --case profile-ext4 --timeout 30
scripts/remote.sh ext4-check --runner spark-3 --target aarch64
scripts/remote.sh host-test --runner spark-3 --target aarch64 --case ext4-read
scripts/remote.sh host-test --target x86_64 --case block
scripts/remote.sh run --runner spark-3 --target aarch64 --case ext4-namespace --timeout 45
ALUMINOS_CURRENT_ENGINE=/absolute/manifest.json@sha256 scripts/remote.sh run --runner spark-2 --target x86_64 --case cxx-ext4 --timeout 30
ALUMINOS_CURRENT_ENGINE=/absolute/manifest.json@sha256 scripts/remote.sh run --runner spark-2 --target x86_64 --case git-ext4 --timeout 30
```

Known completed reports under ignored `target/remote-evidence/`:

- `spark-2/run.kScxs9PD`: both browser/ext4 restart outcomes verified. A fresh
  page sets localStorage, JavaScript and HttpOnly cookies; the second guest
  reads the same state without resetting it. Exact database contents including
  HSTS, both HTTP cookies, final green pixels, e2fsck and immutable resources
  pass independent checks. First boot waits 31 seconds for upstream's existing
  30-second cookie persistence timer; second boot stops on confirmation. This
  is a VM/application restart test, not simulated power-loss safety or orderly
  browser service retirement. Per-phase raw volumes remain in the remote build.
  `spark-3/run.uLP07ZNj` covers protocol/pixel/database, lifecycle, phase-order
  and 8 GiB memory-proof validator regressions.

- `spark-3/run.L17QAgSY`: 180 recovery/operation tests plus donor/interoperability
  and host C reference checks. Checksummed root-parent redirection and non-root
  self-parent entries are rejected before writes; valid parent walks still pass.
  Existing mkdir targets under non-writable parents return EEXIST without writes;
  missing targets still require parent write/search permission.
- `spark-2/run.iAZSqN8A`: two native upstream-storage guests, both outcomes
  verified; Linux SQLite content/isolation oracle, e2fsck and reclamation passed.
  `spark-3/run.bLFceDLB` and `mind/run.yLaWBJOd` qualify the oracle, launch and
  authenticated package admission.
- `spark-3/run.wZFSIBkI`: disposable browser-root preparation and negative
  tests. `toolchains/ext4/browser_volume.py bundle.tar sha256 new-root.raw`
  creates a new 128 MiB image from authenticated resources, checks their contents
  and permissions with e2fsprogs, and provisions `/home/browser` (1000:1000,
  0700) and `/tmp` (01777). It never mounts or formats an existing path. This
  image builder is used by `browser-ext4`.
- `spark-2/run.eQTb7tJb`: CPU browser startup on an ext4 root, engine
  `51ef0d743ceca25863847f8cea208c1c6f7031ce`. Final `browser-google-007.ppm`
  shows the rendered Google page. Replaying `browser_volume.py --verify --profile`
  on the retained volume passed resource/DAC, e2fsck and SQLite checks. The run's
  overall outcome remains **unverified**: its Google diagnostic intentionally
  does not certify search interaction. This is not browser-restart acceptance.
  `spark-3/run.Jek4Reqi` and `mind/run.DHfnUbHY` cover volume/launch/oracle and
  engine packaging regressions. Raw replay notes: `target/ext4-preflight/`.
- `spark-3/run.xqE2kbjZ`: native ARM namespace/capability/lock qualification.
- `spark-2/run.z6hmpMex`: three SQLite guests, including native hot-journal
  recovery and final allocation reclamation; all three outcomes verified.
- `spark-2/run.8no33gRb`: seven Git guests with independent repository/content
  verification and per-guest `ext4-workload.json`.
- `spark-3/run.i0VV9aon`, `mind/run.fMafcT5J`: measurement admission and block
  cache counter/bounds tests.

The Git measurement is one small 69,632-byte-file workload under Spark TCG,
not a Linux comparison or an agent-project benchmark. `component_ns` includes
setup, constructors, captured stdout writes and finalizers; device counts also
include mount metadata. In this run `init` completed 238 FLUSH operations, making
transaction/barrier overhead an explicit optimization target. Cache clean/dirty
peaks were 65,536 / 36,864 bytes and device write concurrency peaked at four.
CPU time and whole-OS peak memory were not measured. Raw reports, disk snapshots
and failed earlier runs remain in ignored local/remote invocation directories.

## Qualification boundary

This qualifies the supported persistent-filesystem subset, not every item in
the initial research roadmap. Arbitrary byte filenames, full agent-project Git
workflows, equivalent Linux performance comparisons and whole-OS CPU/memory
accounting remain future work. The durable-I/O and recovery claims come from
the fault models and native/oracle checks above; successful browser restart
alone cannot establish them. Ordinary A2000/SMP storage deployment is covered by
the two-cycle Mind report above.

`browser-ext4` shares a QMP pump with diagnostic browser cases but has mandatory
page, pixel and database checks. Its final `outcome.json` is authoritative.
Earlier successful reports may also contain an unrelated, obsolete Google
search diagnostic notice; the runner now omits that notice for this case.
