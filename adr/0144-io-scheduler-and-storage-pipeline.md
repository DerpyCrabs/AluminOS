# ADR 0144: Class-Aware I/O Scheduler, Pipelined JBD2 Journal, and Unified File Cache

- Status: Accepted
- Date: 2026-12-05

## Context

AluminOS's original storage path serialized filesystem requests, polled the root NVMe controller, flushed 4–5 times per journal commit, and duplicated clean/dirty caching across personalities:

1. **Root NVMe polled without interrupts**: `ext4_service` spun for 250 µs and yielded behind multi-millisecond GPU/browser turns on every cold NVMe read.
2. **Shallow transports**: NVMe supported only 16 × 1 MiB tags and blocked reads while a FLUSH was pending; `virtio-blk` had queue depth 4; secondary NVMe namespaces re-ran admin Identify per I/O.
3. **No I/O scheduling or mixed R/W concurrency**: `aluminos_block::cache::Cache` excluded concurrent reads and writes, never merged adjacent dirty writes, and had no priority classes to isolate interactive `Demand` reads from background writes or speculative readahead.
4. **FIFO owner head-of-line blocking**: `aluminos_ext4::owner::Owner` allowed only a consecutive prefix of reads to overlap; any metadata op or write blocked all reads behind it, and active mutations took exclusive ownership of the block device.
5. **Synchronous 4–5 FLUSH JBD2 commits**: Every ext4 write flushed ordered data, flushed dirty superblock, flushed journal header, flushed journal body, flushed commit, synchronously checkpointed home blocks, flushed, emptied the journal, and flushed again before replying.
6. **Fragmented caching and conservative readahead**: Readahead started at 16 KiB with 1 speculative lane and no inode-table or readdir-ahead prefetch; Win64 maintained a separate path-keyed cache that broke across renames and duplicated clean bytes already held in the block cache.

## Decision

Redesign the storage pipeline end-to-end across `drivers/nvme`, `drivers/virtio`, `drivers/block`, `services/ext4`, `services/filesystem`, and `kernel` with zero new `unsafe_budget.toml` entries:

1. **Root NVMe MSI-X IRQ & Bounded Hybrid Poll (M0–M1)**:
   - Added `kernel/src/nvme_block.rs` (`#![forbid(unsafe_code)]`) routing NVMe root completions via MSI-X vector 0 to the ext4 owner's `completion_event::Event`.
   - Bounded `ext4_service.rs` hybrid spin to ≤ 10 µs before parking on the hardware completion IRQ.
   - Added `ext4-owner` diagnostic telemetry (`io-waits`, `irq-wakes`, `spin-us`, `spin-hits`, `yields`, `busy-us`, `barrier-waits`, `flushes`, `writes`, `ra-*`, `fc-*`).

2. **Deep Size-Class Transports & FUA (M2, M3)**:
   - Expanded NVMe (`drivers/nvme`) to 64 I/O tags (128 SQ/CQ entries, 16 × 1 MiB + 48 × 64 KiB bounce slots with 2 large slots reserved for `Demand`, O(1) CID free-list), Force Unit Access (`CDW12` bit 30), read-during-flush, and cached-namespace `Device::borrow_admitted`.
   - Expanded `virtio-blk` (`drivers/virtio`) to queue depth 32 (`MAX_QUEUE = 64`, 4 × 1 MiB + 28 × 64 KiB size classes) with read-during-flush.

3. **Kyber-Lite Block Scheduler & Concurrent Block Cache (M3)**:
   - Added `drivers/block/src/sched.rs` (`#![forbid(unsafe_code)]`) implementing 4 `IoClass`es (`Demand`, `Sync`, `Async`, `Speculative`), adaptive `Async`/`Speculative` token caps driven by a 64-bucket log2 `Demand` latency histogram, reserved `Demand` tags, anti-starvation aging, and RAW/WAR/WAW/C1 dependency tracking.
   - Upgraded `drivers/block/src/cache.rs` to overlap reads with dirty writes/flushes, serve RAW hits directly from dirty buffers, merge contiguous same-class dirty writes, pass FUA through, and arm `prepare_wait` for writes and flushes.

4. **Ext4 Port Multiplexer & Conflict-Aware Overtaking (M4)**:
   - Replaced `parallel_read.rs` with `services/ext4/src/mux.rs` (`Mux<D>` + `MuxPort`) so non-conflicting `Demand` and `Speculative` read lanes run concurrently alongside an active foreground mutation.
   - Upgraded `services/ext4/src/owner.rs` with conflict-aware queue overtaking (`ActiveConflict::{None, Inode, Namespace, All}`) and starvation-bounded overtake streaks (`MAX_CONSECUTIVE_OVERTAKES = 8`).

5. **Pipelined JBD2 Journal & Lazy Checkpointing (M5)**:
   - Removed the redundant pre-commit FLUSH in `append.rs` (covered by `Commit`'s single C2 FLUSH), merged header + body writes under 1 covering FLUSH, and issued FUA commit blocks on FUA-capable NVMe (1 FLUSH + 1 FUA per active-ring commit on NVMe; 2 FLUSHes on non-FUA `virtio-blk`).
   - Added `ActiveRing` reuse with `AsyncHomeWrite` (`IoClass::Async` into `Cache::dirty` for C4 RAW coherence), automatic tail advance at > 75% ring occupancy, 5 s idle checkpoint, and clean shutdown checkpoint (`e2fsck -fn` clean, C6).

6. **Adaptive Sequential & Metadata Readahead (M6)**:
   - Upgraded `services/ext4/src/readahead.rs` to start at `max(64 KiB, 4 × request)`, ramp ×2 up to 1 MiB (2 MiB on NVMe after ≥ 8 MiB consumed; 512 KiB on `virtio-blk`), cancel per-inode readahead on random-access misses, and throttle/disable low-efficiency streams (< 50% halve, < 25% disable until reopen).
   - Enabled multi-lane speculative reads in `Mux<D>` (4 NVMe / 2 virtio) plus 32-block (128 KiB) inode-table readahead and readdir-ahead into `Cache::clean`.

7. **Unified Inode-Keyed File Cache & Async Writeback (M7)**:
   - Added `services/filesystem/src/page_cache.rs` and `kernel/src/file_cache.rs` (`#![forbid(unsafe_code)]`, 64 cache-line-aligned shards keyed by `(mount, inode)` with 64 KiB clean folios, optional whole-file `Arc<Vec<u8>>` views, generation-guarded `put_clean_*_if_gen`, per-inode `writeback_in_flight`, errseq error tracking, and desktop writeback watermarks: 32 MiB bg / 128 MiB throttle / 5 s expire / 1 s owner tick / ≤ 4 MiB per inode per pass).
   - Routed `ext4_native` reads/syncs and Win64 clean mappings/flushes through `file_cache`, drove 1 s periodic and clean-shutdown writeback inside `ext4_service.rs` via `Request::OpenInode`, and shrank the block clean cache in `ext4_mount.rs` to metadata-focused sizing (8–32 MiB).

## Consequences

- **Benefits**: Cold I/O parks cleanly on NVMe/virtio hardware IRQs instead of spinning behind GPU turns; interactive `Demand` reads overtake and overlap background writes and mutations; small ext4 commits drop from 4–5 FLUSHes to 1 FLUSH + 1 FUA on NVMe (2 FLUSHes on virtio-blk); directory scans prefetch 32-block inode-table chunks in a single speculative read; native and Win64 share one inode-keyed page cache without path-rename races or double caching.
- **Constraints**: Crashed images with lazy checkpointing legitimately retain `INCOMPAT_RECOVER` until `recover_for_mount` replays the active ring; clean shutdown always drains `file_cache` dirty plans and runs final journal checkpointing before unmounting.
